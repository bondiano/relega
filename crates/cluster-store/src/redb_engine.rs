//! `redb`-backed materialized shard storage engine implementing [`OpaqueStateEngine`].
//!
//! Each shard owns an independent ACID `redb::Database` (backed either by a real file on disk
//! or a custom [`redb::StorageBackend`] such as `ClusterFs` for deterministic crash testing).
//! Committed `Command::OpaqueLog` batches execute in exact consensus slot order inside one
//! `redb::WriteTransaction` alongside `meta.applied_slot`, linearizable `ReadIndex` queries
//! execute directly against non-blocking `redb::ReadTransaction` MVCC snapshots, and multi-GB
//! catch-up snapshots stream in bounded chunks with `O(chunk_size)` memory.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use redb::backends::FileBackend;
use redb::{
    BackendError, Builder, Database, Durability, ReadableDatabase, ReadableTable, StorageBackend,
    TableDefinition,
};
use relega_cluster_net::{
    OpaqueApplyError, OpaqueQueryError, OpaqueSlotBatch, OpaqueSnapshotChunk, OpaqueStateEngine,
};
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::metadata::{
    METADATA_LOG_NAMESPACE, MetadataOp, MetadataReply, MetadataState, apply_metadata_op,
    range_contains,
};
use crate::protocol::{
    DURABLE_LOG_NAMESPACE, DurableLogOp, DurableQuery, DurableReply, WireDurableError,
    WireDurableReceipt, stream_routing_key,
};
use crate::redb_apply::{apply_admit_run, apply_op, run_query};
use crate::telemetry::{
    record_redb_apply, record_redb_checkpoint, render_store_prometheus_metrics,
};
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
/// Secondary insertion-order index `(seq, op_key) -> owner_address` enabling oldest-first
/// domain-op pruning and address-scoped range splits without `2^N` cloning.
pub(crate) const DOMAIN_OPS_AGE_TABLE: TableDefinition<'_, (u64, &str), &str> =
    TableDefinition::new("domain_ops_age");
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
/// Replicated sharded key-value entries & high-water version tombstones (`K02`–`K06`).
pub(crate) const KV_DATA_TABLE: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("kv_data");

pub(crate) const META_APPLIED_SLOT_KEY: &str = "applied_slot";
pub(crate) const META_NEXT_DOMAIN_OP_SEQ_KEY: &str = "next_domain_op_seq";
pub(crate) const META_KV_LOGICAL_MS_KEY: &str = "kv_logical_ms";
pub(crate) const META_STATE_KEY: &str = "metadata_state";
pub(crate) const SHARD_FENCE_KEY: &str = "shard_fence";

/// Persisted KV record inside [`KV_DATA_TABLE`], retaining `version` on delete/expiry tombstones
/// so re-creation strictly increments versions and rejects stale CAS/CAD epochs (`K01`–`K04`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredKvEntry {
    /// `Some(bytes)` while live, `None` when tombstoned after delete.
    pub(crate) value: Option<Vec<u8>>,
    /// Strictly monotonic per-key version preserved across deletes and expirations.
    pub(crate) version: u64,
    /// Optional replicated logical-clock expiry deadline in epoch milliseconds (exclusive).
    pub(crate) expires_at_ms: Option<u64>,
}
const SNAP_MAGIC: [u8; 4] = *b"RLRS";
const SNAP_VERSION_V1: u16 = 1;
const SNAP_VERSION: u16 = 2;
const MAX_SNAP_FIELD_BYTES: usize = 16 * 1024 * 1024;
const SNAP_SESSION_TTL: Duration = Duration::from_secs(300);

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
    #[serde(default)]
    pub(crate) delivered_leases: BTreeMap<u64, u64>,
    pub(crate) buffered_acks: BTreeSet<u64>,
}

struct ExportSession {
    shard: usize,
    base_slot: u64,
    total_bytes: u64,
    path: PathBuf,
    file: File,
    created_at: Instant,
}

struct InstallSession {
    shard: usize,
    base_slot: u64,
    expected_offset: u64,
    path: PathBuf,
    writer: Option<BufWriter<File>>,
    created_at: Instant,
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

type BackendFactory = Arc<dyn Fn(usize) -> Result<Box<dyn StorageBackend>, String> + Send + Sync>;

/// Per-shard synchronization controller allowing `WalBackedCheckpoint` `Durability::None`
/// transactions to defer `redb::TransactionalMemory::grow()`'s file-extension `fsync` until the
/// next `Durability::Immediate` checkpoint (before any on-disk header ever references the grown
/// layout), preserving exact `redb` crash-safety while eliminating hidden hot-path `fsync`s.
#[derive(Debug, Default)]
struct DeferSyncHandle {
    defer_sync: AtomicBool,
    growth_sync_pending: AtomicBool,
}

struct DeferSyncGuard<'a> {
    ctrl: &'a DeferSyncHandle,
}

impl Drop for DeferSyncGuard<'_> {
    fn drop(&mut self) {
        self.ctrl.defer_sync.store(false, Ordering::Release);
    }
}

#[derive(Debug)]
struct DeferSyncBackend {
    inner: Arc<dyn StorageBackend>,
    ctrl: Arc<DeferSyncHandle>,
}

impl StorageBackend for DeferSyncBackend {
    fn len(&self) -> Result<u64, BackendError> {
        self.inner.len()
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Result<(), BackendError> {
        self.inner.read(offset, out)
    }

    fn set_len(&self, len: u64) -> Result<(), BackendError> {
        self.inner.set_len(len)
    }

    fn sync_data(&self) -> Result<(), BackendError> {
        if self.ctrl.defer_sync.load(Ordering::Acquire) {
            self.ctrl.growth_sync_pending.store(true, Ordering::Release);
            return Ok(());
        }
        self.ctrl
            .growth_sync_pending
            .store(false, Ordering::Release);
        self.inner.sync_data()
    }

    fn write(&self, offset: u64, data: &[u8]) -> Result<(), BackendError> {
        self.inner.write(offset, data)
    }

    fn close(&self) -> Result<(), BackendError> {
        self.inner.close()
    }

    fn try_lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Result<bool, BackendError> {
        self.inner.try_lock_range(start, end)
    }

    fn try_lock_shared_range(
        &self,
        start: Bound<u64>,
        end: Bound<u64>,
    ) -> Result<bool, BackendError> {
        self.inner.try_lock_shared_range(start, end)
    }

    fn lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Result<(), BackendError> {
        self.inner.lock_range(start, end)
    }

    fn lock_shared_range(&self, start: Bound<u64>, end: Bound<u64>) -> Result<(), BackendError> {
        self.inner.lock_shared_range(start, end)
    }

    fn unlock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Result<(), BackendError> {
        self.inner.unlock_range(start, end)
    }

    fn query_lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Result<bool, BackendError> {
        self.inner.query_lock_range(start, end)
    }
}

#[derive(Clone)]
struct ShardHandle {
    db: Arc<Database>,
    backend: Arc<dyn StorageBackend>,
    sync_ctrl: Arc<DeferSyncHandle>,
}

impl ShardHandle {
    fn open_with_shared_backend(backend: Arc<dyn StorageBackend>) -> Result<Self, StoreError> {
        let sync_ctrl = Arc::new(DeferSyncHandle::default());
        let wrapped = DeferSyncBackend {
            inner: Arc::clone(&backend),
            ctrl: Arc::clone(&sync_ctrl),
        };
        let db = Builder::new()
            .create_with_backend(wrapped)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        init_all_tables(&db)?;
        Ok(Self {
            db: Arc::new(db),
            backend,
            sync_ctrl,
        })
    }

    fn open_file(path: &Path) -> Result<Self, StoreError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let backend: Arc<dyn StorageBackend> = Arc::new(FileBackend::new(file));
        Self::open_with_shared_backend(backend)
    }

    fn enter_non_durable(&self) -> DeferSyncGuard<'_> {
        self.sync_ctrl.defer_sync.store(true, Ordering::Release);
        DeferSyncGuard {
            ctrl: &self.sync_ctrl,
        }
    }

    fn flush_deferred_growth(&self) -> Result<(), String> {
        if self
            .sync_ctrl
            .growth_sync_pending
            .swap(false, Ordering::AcqRel)
            && let Err(err) = self.backend.sync_data()
        {
            self.sync_ctrl
                .growth_sync_pending
                .store(true, Ordering::Release);
            return Err(err.to_string());
        }
        Ok(())
    }
}

/// Durability strategy for [`RedbShardStore`] write transactions.
///
/// Defaults to [`Self::WalBackedCheckpoint`]: hot committed slot batches materialize with
/// `redb::Durability::None` (durability is 100% guaranteed by the `F_FULLFSYNC`/`fdatasync`
/// Paxos WAL), while `redb` flushes a `Durability::Immediate` checkpoint periodically AND
/// strictly before any Paxos WAL compaction (`paxos.base_slot <= redb.checkpointed_slot`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedbDurabilityMode {
    /// Default: `Durability::None` on hot batches backed by `fsync`ed Paxos WAL + periodic
    /// and mandatory pre-compaction `Durability::Immediate` checkpoints.
    WalBackedCheckpoint {
        /// Maximum elapsed wall-clock time before forcing an `Immediate` `redb` checkpoint.
        checkpoint_interval: Duration,
        /// Maximum uncheckpointed committed slots before forcing an `Immediate` `redb` checkpoint.
        checkpoint_slots: u64,
    },
    /// Opt-in strict mode: every `apply_batch` / `apply_slots_batch` commits with
    /// `redb::Durability::Immediate` (`F_FULLFSYNC`/`fdatasync` on every batch).
    ImmediatePerBatch,
}

impl Default for RedbDurabilityMode {
    fn default() -> Self {
        Self::WalBackedCheckpoint {
            checkpoint_interval: Duration::from_secs(5),
            checkpoint_slots: 512,
        }
    }
}

/// Multi-shard Bifrost state engine backed by one ACID `redb::Database` per hosted shard.
pub struct RedbShardStore {
    data_dir: Option<PathBuf>,
    backend_factory: Option<BackendFactory>,
    durability_mode: RedbDurabilityMode,
    checkpoints: Mutex<BTreeMap<usize, (u64, Instant)>>,
    staging_dir: PathBuf,
    shards: RwLock<BTreeMap<usize, ShardHandle>>,
    next_snapshot_id: AtomicU64,
    exports: Mutex<BTreeMap<u64, ExportSession>>,
    installs: Mutex<BTreeMap<(usize, u64), InstallSession>>,
}

impl fmt::Debug for RedbShardStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shard_ids: Vec<usize> = self
            .shards
            .read()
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
        cleanup_staging_dir(&staging_dir);
        let mut map = BTreeMap::new();
        for shard in shards {
            let db_path = dir.join(format!("shard_{shard}.redb"));
            map.insert(shard, ShardHandle::open_file(&db_path)?);
        }
        Ok(Self {
            data_dir: Some(dir.to_path_buf()),
            backend_factory: None,
            durability_mode: RedbDurabilityMode::default(),
            checkpoints: Mutex::new(BTreeMap::new()),
            staging_dir,
            shards: RwLock::new(map),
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
        cleanup_staging_dir(&staging_dir);
        let backend_arc: Arc<dyn StorageBackend> = Arc::new(backend);
        let handle = ShardHandle::open_with_shared_backend(backend_arc)?;
        let mut map = BTreeMap::new();
        map.insert(shard, handle);
        Ok(Self {
            data_dir: None,
            backend_factory: None,
            durability_mode: RedbDurabilityMode::default(),
            checkpoints: Mutex::new(BTreeMap::new()),
            staging_dir,
            shards: RwLock::new(map),
            next_snapshot_id: AtomicU64::new(1),
            exports: Mutex::new(BTreeMap::new()),
            installs: Mutex::new(BTreeMap::new()),
        })
    }

    /// Configure the [`RedbDurabilityMode`] (defaults to [`RedbDurabilityMode::WalBackedCheckpoint`]).
    #[must_use]
    pub const fn with_durability_mode(mut self, mode: RedbDurabilityMode) -> Self {
        self.durability_mode = mode;
        self
    }

    /// Active [`RedbDurabilityMode`] configured for this store.
    #[must_use]
    pub const fn durability_mode(&self) -> RedbDurabilityMode {
        self.durability_mode
    }

    /// Attach a custom [`StorageBackend`] factory used by [`OpaqueStateEngine::mount_shard_runtime`]
    /// when dynamically mounting split/rebalanced shards (for example in deterministic crash-FS sims).
    #[must_use]
    pub fn with_backend_factory<F>(mut self, factory: F) -> Self
    where
        F: Fn(usize) -> Result<Box<dyn StorageBackend>, String> + Send + Sync + 'static,
    {
        self.backend_factory = Some(Arc::new(factory));
        self
    }

    /// Dynamically mount a new file-backed shard database at runtime (used by online split/rebalance).
    pub fn mount_shard(&self, dir: impl AsRef<Path>, shard: usize) -> Result<(), StoreError> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir)?;
        let db_path = dir.join(format!("shard_{shard}.redb"));
        let handle = ShardHandle::open_file(&db_path)?;
        self.shards
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, handle);
        Ok(())
    }

    /// Dynamically mount a shard database backed by a custom [`StorageBackend`]
    /// (for deterministic multi-shard and online-split crash-FS simulations).
    pub fn mount_shard_with_backend<B>(&self, shard: usize, backend: B) -> Result<(), StoreError>
    where
        B: StorageBackend + 'static,
    {
        let backend_arc: Arc<dyn StorageBackend> = Arc::new(backend);
        let handle = ShardHandle::open_with_shared_backend(backend_arc)?;
        self.shards
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, handle);
        Ok(())
    }

    /// Unmount a shard database cleanly at runtime.
    pub fn unmount_shard(&self, shard: usize) -> bool {
        self.shards
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&shard)
            .is_some()
    }

    /// Unmount `shard` and delete its `shard_{shard}.redb` file if backed by a data directory.
    pub fn unmount_and_remove_shard(&self, shard: usize) -> bool {
        let removed = self.unmount_shard(shard);
        if let Some(ref dir) = self.data_dir {
            let _ = fs::remove_file(dir.join(format!("shard_{shard}.redb")));
        }
        removed
    }

    /// List all shard IDs currently mounted in this store.
    #[must_use]
    pub fn mounted_shards(&self) -> Vec<usize> {
        self.shards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }

    fn shard_handle(&self, shard: usize) -> Result<ShardHandle, StoreError> {
        self.shards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&shard)
            .cloned()
            .ok_or(StoreError::UnknownShard(shard))
    }

    fn shard_db(&self, shard: usize) -> Result<Arc<Database>, StoreError> {
        self.shard_handle(shard).map(|h| h.db)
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
            .open_table(DOMAIN_OPS_AGE_TABLE)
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
        let _ = wtx
            .open_table(KV_DATA_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
    }
    wtx.commit().map_err(|e| StoreError::Redb(e.to_string()))?;
    Ok(())
}

fn cleanup_staging_dir(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let _ = fs::remove_file(entry.path());
    }
}

fn reap_stale_export_sessions(exports: &mut BTreeMap<u64, ExportSession>) {
    let now = Instant::now();
    let stale: Vec<u64> = exports
        .iter()
        .filter(|(_, s)| now.saturating_duration_since(s.created_at) >= SNAP_SESSION_TTL)
        .map(|(&id, _)| id)
        .collect();
    for id in stale {
        if let Some(done) = exports.remove(&id) {
            let _ = fs::remove_file(done.path);
        }
    }
}

fn reap_stale_install_sessions(installs: &mut BTreeMap<(usize, u64), InstallSession>) {
    let now = Instant::now();
    let stale: Vec<(usize, u64)> = installs
        .iter()
        .filter(|(_, s)| now.saturating_duration_since(s.created_at) >= SNAP_SESSION_TTL)
        .map(|(&k, _)| k)
        .collect();
    for k in stale {
        if let Some(done) = installs.remove(&k) {
            let _ = fs::remove_file(done.path);
        }
    }
}

impl RedbShardStore {
    fn next_checkpoint_deadline(
        shard: usize,
        checkpoint_interval: Duration,
        initial: bool,
    ) -> Instant {
        let now = Instant::now();
        if !initial {
            return now + checkpoint_interval;
        }
        let interval_ms = u64::try_from(checkpoint_interval.as_millis()).unwrap_or(u64::MAX);
        let stagger_ms = if interval_ms > 1 {
            // Deterministic golden-ratio phase spread across [0, checkpoint_interval) so
            // multi-shard nodes never trigger a simultaneous N-shard fsync thundering herd.
            ((shard as u64).wrapping_mul(618) % 1_000) * interval_ms / 1_000
        } else {
            0
        };
        now + checkpoint_interval + Duration::from_millis(stagger_ms)
    }

    fn should_checkpoint_now(&self, shard: usize, final_slot: u64) -> bool {
        match self.durability_mode {
            RedbDurabilityMode::ImmediatePerBatch => true,
            RedbDurabilityMode::WalBackedCheckpoint {
                checkpoint_interval,
                checkpoint_slots,
            } => {
                let mut guard = self
                    .checkpoints
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let (last_slot, next_due) = *guard.entry(shard).or_insert_with(|| {
                    (
                        0,
                        Self::next_checkpoint_deadline(shard, checkpoint_interval, true),
                    )
                });
                final_slot.saturating_sub(last_slot) >= checkpoint_slots.max(1)
                    || Instant::now() >= next_due
            }
        }
    }

    fn record_checkpoint(&self, shard: usize, slot: u64) {
        let next_due = match self.durability_mode {
            RedbDurabilityMode::ImmediatePerBatch => Instant::now(),
            RedbDurabilityMode::WalBackedCheckpoint {
                checkpoint_interval,
                ..
            } => Self::next_checkpoint_deadline(shard, checkpoint_interval, false),
        };
        self.checkpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, (slot, next_due));
        record_redb_checkpoint();
        debug!(shard, slot, "flushed durable redb Immediate checkpoint");
    }
}

impl OpaqueStateEngine for RedbShardStore {
    fn apply_is_nonblocking(&self, shard: usize, final_slot: u64) -> bool {
        !self.should_checkpoint_now(shard, final_slot)
    }

    fn apply_batch(
        &self,
        shard: usize,
        slot: u64,
        entries: &[(u64, &[u8])],
    ) -> Result<Vec<Vec<u8>>, OpaqueApplyError> {
        let started = Instant::now();
        let handle = self
            .shard_handle(shard)
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        let mut wtx = handle
            .db
            .begin_write()
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        let already_applied = {
            let meta = wtx
                .open_table(META_TABLE)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
            meta.get(META_APPLIED_SLOT_KEY)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?
                .map_or(0, |v| v.value())
        };
        if slot <= already_applied {
            // Idempotent crash-recovery skip: this slot was already durably committed to redb.
            return Ok(vec![Vec::new(); entries.len()]);
        }
        let expected_slot = already_applied.saturating_add(1);
        if slot > expected_slot {
            return Err(OpaqueApplyError::SlotGap {
                expected: expected_slot,
                got: slot,
            });
        }

        let do_checkpoint = self.should_checkpoint_now(shard, slot);
        let defer_guard = if do_checkpoint {
            None
        } else {
            wtx.set_durability(Durability::None)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
            Some(handle.enter_non_durable())
        };

        let mut replies = Vec::with_capacity(entries.len());
        for &(namespace, payload) in entries {
            if namespace == DURABLE_LOG_NAMESPACE {
                let reply = match serde_json::from_slice::<DurableLogOp>(payload) {
                    Ok(op) => apply_op(&wtx, op),
                    Err(err) => DurableReply::Err(WireDurableError::Corruption(format!(
                        "corrupt DurableLogOp: {err}"
                    ))),
                };
                if let DurableReply::Err(WireDurableError::Storage(msg)) = reply {
                    drop(wtx);
                    return Err(OpaqueApplyError::Storage(msg));
                }
                replies.push(serde_json::to_vec(&reply).unwrap_or_default());
            } else if namespace == METADATA_LOG_NAMESPACE {
                let reply = apply_metadata_entry(&wtx, payload)?;
                replies.push(serde_json::to_vec(&reply).unwrap_or_default());
            } else {
                replies.push(Vec::new());
            }
        }
        {
            let mut meta = wtx
                .open_table(META_TABLE)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
            let _ = meta
                .insert(META_APPLIED_SLOT_KEY, slot)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        }
        if do_checkpoint {
            handle
                .flush_deferred_growth()
                .map_err(OpaqueApplyError::Storage)?;
        }
        wtx.commit()
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        drop(defer_guard);
        record_redb_apply(started.elapsed());
        if do_checkpoint {
            self.record_checkpoint(shard, slot);
        }
        Ok(replies)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "batched multi-slot ACID transaction applies consecutive Admit runs and checkpoint policy together"
    )]
    fn apply_slots_batch(
        &self,
        shard: usize,
        slots: &[OpaqueSlotBatch],
    ) -> Result<Vec<Vec<Vec<u8>>>, OpaqueApplyError> {
        if slots.is_empty() {
            return Ok(Vec::new());
        }
        let started = Instant::now();
        let handle = self
            .shard_handle(shard)
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        let mut wtx = handle
            .db
            .begin_write()
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        let mut current_applied = {
            let meta = wtx
                .open_table(META_TABLE)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
            meta.get(META_APPLIED_SLOT_KEY)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?
                .map_or(0, |v| v.value())
        };
        let planned_final_slot = slots
            .iter()
            .map(|(s, _)| *s)
            .max()
            .unwrap_or(current_applied);
        let do_checkpoint = self.should_checkpoint_now(shard, planned_final_slot);
        let defer_guard = if do_checkpoint {
            None
        } else {
            wtx.set_durability(Durability::None)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
            Some(handle.enter_non_durable())
        };
        let mut final_slot = current_applied;
        let mut all_replies = Vec::with_capacity(slots.len());
        let mut mutated = false;

        for (slot, entries) in slots {
            let slot = *slot;
            if slot <= current_applied {
                all_replies.push(vec![Vec::new(); entries.len()]);
                continue;
            }
            let expected_slot = current_applied.saturating_add(1);
            if slot > expected_slot {
                drop(wtx);
                return Err(OpaqueApplyError::SlotGap {
                    expected: expected_slot,
                    got: slot,
                });
            }
            let mut slot_replies = Vec::with_capacity(entries.len());
            let mut idx = 0_usize;
            while idx < entries.len() {
                if entries[idx].0 == DURABLE_LOG_NAMESPACE {
                    let mut admit_run = Vec::new();
                    let mut probe = idx;
                    while probe < entries.len() && entries[probe].0 == DURABLE_LOG_NAMESPACE {
                        match serde_json::from_slice::<DurableLogOp>(&entries[probe].1) {
                            Ok(op @ DurableLogOp::Admit { .. }) => {
                                admit_run.push(op);
                                probe += 1;
                            }
                            Ok(other) => {
                                if admit_run.is_empty() {
                                    let reply = apply_op(&wtx, other);
                                    if let DurableReply::Err(WireDurableError::Storage(msg)) = reply
                                    {
                                        drop(wtx);
                                        return Err(OpaqueApplyError::Storage(msg));
                                    }
                                    slot_replies
                                        .push(serde_json::to_vec(&reply).unwrap_or_default());
                                    probe += 1;
                                }
                                break;
                            }
                            Err(err) => {
                                if admit_run.is_empty() {
                                    let reply = DurableReply::Err(WireDurableError::Corruption(
                                        format!("corrupt DurableLogOp: {err}"),
                                    ));
                                    slot_replies
                                        .push(serde_json::to_vec(&reply).unwrap_or_default());
                                    probe += 1;
                                }
                                break;
                            }
                        }
                    }
                    if !admit_run.is_empty() {
                        for reply in apply_admit_run(&wtx, admit_run) {
                            if let DurableReply::Err(WireDurableError::Storage(msg)) = reply {
                                drop(wtx);
                                return Err(OpaqueApplyError::Storage(msg));
                            }
                            slot_replies.push(serde_json::to_vec(&reply).unwrap_or_default());
                        }
                    }
                    idx = probe;
                } else if entries[idx].0 == METADATA_LOG_NAMESPACE {
                    let reply = apply_metadata_entry(&wtx, &entries[idx].1)?;
                    slot_replies.push(serde_json::to_vec(&reply).unwrap_or_default());
                    idx += 1;
                } else {
                    slot_replies.push(Vec::new());
                    idx += 1;
                }
            }
            current_applied = slot;
            final_slot = slot;
            mutated = true;
            all_replies.push(slot_replies);
        }

        if !mutated {
            return Ok(all_replies);
        }

        {
            let mut meta = wtx
                .open_table(META_TABLE)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
            let _ = meta
                .insert(META_APPLIED_SLOT_KEY, final_slot)
                .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        }
        if do_checkpoint {
            handle
                .flush_deferred_growth()
                .map_err(OpaqueApplyError::Storage)?;
        }
        wtx.commit()
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        drop(defer_guard);
        record_redb_apply(started.elapsed());
        if do_checkpoint {
            self.record_checkpoint(shard, final_slot);
        }
        Ok(all_replies)
    }

    fn query(
        &self,
        shard: usize,
        at_slot: u64,
        request: &[u8],
    ) -> Result<Vec<u8>, OpaqueQueryError> {
        let db = self
            .shard_db(shard)
            .map_err(|e| OpaqueQueryError::Storage(e.to_string()))?;
        let req: DurableQuery = serde_json::from_slice(request)
            .map_err(|e| OpaqueQueryError::Storage(format!("decode query: {e}")))?;
        let rtx = db
            .begin_read()
            .map_err(|e| OpaqueQueryError::Storage(e.to_string()))?;
        let applied = rtx
            .open_table(META_TABLE)
            .map_err(|e| OpaqueQueryError::Storage(e.to_string()))?
            .get(META_APPLIED_SLOT_KEY)
            .map_err(|e| OpaqueQueryError::Storage(e.to_string()))?
            .map_or(0, |v| v.value());
        if applied < at_slot {
            return Err(OpaqueQueryError::Behind {
                applied,
                required: at_slot,
            });
        }
        let reply = run_query(&rtx, req);
        serde_json::to_vec(&reply).map_err(|e| OpaqueQueryError::Storage(e.to_string()))
    }

    fn applied_slot(&self, shard: usize) -> u64 {
        self.applied_slot_for(shard)
    }

    fn checkpoint(&self, shard: usize) -> Result<u64, String> {
        let handle = self.shard_handle(shard).map_err(|e| e.to_string())?;
        handle.flush_deferred_growth()?;
        let mut wtx = handle.db.begin_write().map_err(|e| e.to_string())?;
        wtx.set_durability(Durability::Immediate)
            .map_err(|e| e.to_string())?;
        let applied = {
            let mut meta = wtx.open_table(META_TABLE).map_err(|e| e.to_string())?;
            let current = meta
                .get(META_APPLIED_SLOT_KEY)
                .map_err(|e| e.to_string())?
                .map_or(0, |v| v.value());
            // Write back `current` explicitly so redb never elides the Immediate fsync commit.
            let _ = meta
                .insert(META_APPLIED_SLOT_KEY, current)
                .map_err(|e| e.to_string())?;
            current
        };
        wtx.commit().map_err(|e| e.to_string())?;
        self.record_checkpoint(shard, applied);
        Ok(applied)
    }

    fn mount_shard_runtime(&self, shard: usize) -> Result<(), String> {
        if self.shard_db(shard).is_ok() {
            return Ok(());
        }
        if let Some(ref factory) = self.backend_factory {
            let backend = factory(shard)?;
            let backend_arc: Arc<dyn StorageBackend> = Arc::from(backend);
            let handle =
                ShardHandle::open_with_shared_backend(backend_arc).map_err(|e| e.to_string())?;
            self.shards
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(shard, handle);
            return Ok(());
        }
        let Some(ref dir) = self.data_dir else {
            return Err(String::from(
                "RedbShardStore opened without data_dir or backend_factory cannot mount shards at runtime",
            ));
        };
        self.mount_shard(dir, shard).map_err(|e| e.to_string())
    }

    fn unmount_shard_runtime(&self, shard: usize) -> Result<(), String> {
        let _ = self.unmount_shard(shard);
        Ok(())
    }

    fn export_key_range(
        &self,
        shard: usize,
        range_lo: &[u8],
        range_hi: &[u8],
        chunk_bytes: usize,
    ) -> Result<(u64, Vec<Vec<u8>>), String> {
        self.export_key_range_chunks(shard, range_lo, range_hi, chunk_bytes)
            .map_err(|e| e.to_string())
    }

    fn prometheus_metrics_fragment(&self) -> String {
        render_store_prometheus_metrics()
    }

    fn export_snapshot_chunk(
        &self,
        shard: usize,
        snapshot_id: u64,
        offset: u64,
        max_bytes: usize,
    ) -> Result<OpaqueSnapshotChunk, String> {
        let max_bytes = max_bytes.clamp(1024, 1024 * 1024);
        {
            let mut guard = self.exports.lock().unwrap_or_else(PoisonError::into_inner);
            reap_stale_export_sessions(&mut guard);
        }
        let snap_id = if snapshot_id == 0 {
            let id = self.next_snapshot_id.fetch_add(1, Ordering::Relaxed);
            let db = self.shard_db(shard).map_err(|e| e.to_string())?;
            let path = self
                .staging_dir
                .join(format!("export_s{shard}_id{id}.snap"));
            let (base_slot, total_bytes) = stream_mvcc_to_file(&db, &path)?;
            let file = File::open(&path).map_err(|e| e.to_string())?;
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
                        file,
                        created_at: Instant::now(),
                    },
                );
            id
        } else {
            snapshot_id
        };

        let mut guard = self.exports.lock().unwrap_or_else(PoisonError::into_inner);
        let sess = guard
            .get_mut(&snap_id)
            .ok_or_else(|| format!("unknown snapshot export session {snap_id}"))?;
        if sess.shard != shard {
            return Err(String::from("snapshot session shard mismatch"));
        }
        let base_slot = sess.base_slot;
        let total_bytes = sess.total_bytes;

        if offset > total_bytes {
            return Err(format!("snapshot offset {offset} > total {total_bytes}"));
        }
        let remaining = total_bytes - offset;
        let to_read = usize::try_from(remaining)
            .unwrap_or(max_bytes)
            .min(max_bytes);
        let mut buf = vec![0_u8; to_read];
        sess.file
            .seek(SeekFrom::Start(offset))
            .map_err(|e| e.to_string())?;
        sess.file.read_exact(&mut buf).map_err(|e| e.to_string())?;

        let is_last = offset.saturating_add(to_read as u64) >= total_bytes;
        if is_last && let Some(done) = guard.remove(&snap_id) {
            drop(done.file);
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
            reap_stale_install_sessions(&mut installs);
            let staging_path = self
                .staging_dir
                .join(format!("install_s{shard}_id{}.snap", chunk.snapshot_id));
            let sess = match installs.entry(key) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => {
                    let file = File::create(&staging_path).map_err(|err| err.to_string())?;
                    e.insert(InstallSession {
                        shard,
                        base_slot: chunk.base_slot,
                        expected_offset: 0,
                        path: staging_path,
                        writer: Some(BufWriter::with_capacity(256 * 1024, file)),
                        created_at: Instant::now(),
                    })
                }
            };
            if sess.shard != shard || sess.base_slot != chunk.base_slot {
                return Err(String::from("snapshot install metadata mismatch"));
            }
            if chunk.offset != sess.expected_offset {
                return Err(format!(
                    "out-of-order snapshot chunk: expected offset {}, got {}",
                    sess.expected_offset, chunk.offset
                ));
            }
            if let Some(ref mut w) = sess.writer {
                w.write_all(&chunk.data).map_err(|e| e.to_string())?;
                if chunk.is_last {
                    w.flush().map_err(|e| e.to_string())?;
                }
            } else {
                return Err(String::from("snapshot install writer already closed"));
            }
            if chunk.is_last {
                sess.writer = None;
            }
            sess.expected_offset = sess.expected_offset.saturating_add(chunk.data.len() as u64);
            sess.path.clone()
        };

        if chunk.is_last {
            let handle = self.shard_handle(shard).map_err(|e| e.to_string())?;
            handle.flush_deferred_growth()?;
            let res = load_mvcc_from_file(&handle.db, &path, chunk.base_slot);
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

// Share the 4 KiB table. Debug builds can copy a const array on every lookup.
static CRC32_TABLES: [[u32; 256]; 4] = {
    let mut tables = [[0_u32; 256]; 4];
    let mut i = 0_u32;
    while i < 256 {
        let mut crc = i;
        let mut j = 0;
        while j < 8 {
            let mask = 0_u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            j += 1;
        }
        tables[0][i as usize] = crc;
        i += 1;
    }
    let mut t = 1_usize;
    while t < 4 {
        let mut k = 0_usize;
        while k < 256 {
            let prev = tables[t - 1][k];
            tables[t][k] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            k += 1;
        }
        t += 1;
    }
    tables
};

struct Crc32Hasher(u32);

impl Crc32Hasher {
    const fn new() -> Self {
        Self(0xFFFF_FFFF)
    }

    fn update(&mut self, bytes: &[u8]) {
        let mut crc = self.0;
        let (chunks, rem) = bytes.as_chunks::<4>();
        for &[b0, b1, b2, b3] in chunks {
            crc ^= u32::from_le_bytes([b0, b1, b2, b3]);
            crc = CRC32_TABLES[3][(crc & 0xFF) as usize]
                ^ CRC32_TABLES[2][((crc >> 8) & 0xFF) as usize]
                ^ CRC32_TABLES[1][((crc >> 16) & 0xFF) as usize]
                ^ CRC32_TABLES[0][((crc >> 24) & 0xFF) as usize];
        }
        for &b in rem {
            let idx = ((crc ^ u32::from(b)) & 0xFF) as usize;
            crc = (crc >> 8) ^ CRC32_TABLES[0][idx];
        }
        self.0 = crc;
    }

    const fn finalize(self) -> u32 {
        !self.0
    }
}

struct HashingWriter<W> {
    inner: W,
    hasher: Crc32Hasher,
}

impl<W: Write> HashingWriter<W> {
    const fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Crc32Hasher::new(),
        }
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct BufferedHashingWriter<W: Write> {
    buf: BufWriter<HashingWriter<W>>,
}

impl<W: Write> BufferedHashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            buf: BufWriter::with_capacity(256 * 1024, HashingWriter::new(inner)),
        }
    }

    fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        self.buf.write_all(data).map_err(|e| e.to_string())
    }

    fn finish_with_crc(mut self) -> Result<(), String> {
        self.buf.flush().map_err(|e| e.to_string())?;
        let mut hw = self
            .buf
            .into_inner()
            .map_err(|e| e.into_error().to_string())?;
        let sum = hw.hasher.finalize();
        hw.inner
            .write_all(&sum.to_be_bytes())
            .map_err(|e| e.to_string())?;
        hw.inner.flush().map_err(|e| e.to_string())
    }
}

fn write_u32<W: Write>(w: &mut BufferedHashingWriter<W>, v: u32) -> Result<(), String> {
    w.write_all(&v.to_be_bytes())
}

fn write_u64<W: Write>(w: &mut BufferedHashingWriter<W>, v: u64) -> Result<(), String> {
    w.write_all(&v.to_be_bytes())
}

fn write_bytes<W: Write>(w: &mut BufferedHashingWriter<W>, b: &[u8]) -> Result<(), String> {
    let len = u32::try_from(b.len()).map_err(|_| String::from("snapshot field too large"))?;
    write_u32(w, len)?;
    w.write_all(b)
}

fn read_u8<R: Read>(r: &mut R) -> Result<Option<u8>, String> {
    let mut b = [0_u8; 1];
    match r.read(&mut b) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(b[0])),
        Err(e) => Err(e.to_string()),
    }
}

fn read_u32<R: Read>(r: &mut R) -> Result<u32, String> {
    let mut b = [0_u8; 4];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_be_bytes(b))
}

fn read_u64<R: Read>(r: &mut R) -> Result<u64, String> {
    let mut b = [0_u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u64::from_be_bytes(b))
}

fn read_i64<R: Read>(r: &mut R) -> Result<i64, String> {
    let mut b = [0_u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(i64::from_be_bytes(b))
}

fn read_bytes<R: Read>(r: &mut R) -> Result<Vec<u8>, String> {
    let len =
        usize::try_from(read_u32(r)?).map_err(|_| String::from("snapshot length overflow"))?;
    if len > MAX_SNAP_FIELD_BYTES {
        return Err(format!(
            "snapshot field length {len} exceeds maximum {MAX_SNAP_FIELD_BYTES}"
        ));
    }
    let mut buf = vec![0_u8; len];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

fn read_string<R: Read>(r: &mut R) -> Result<String, String> {
    let raw = read_bytes(r)?;
    String::from_utf8(raw).map_err(|e| e.to_string())
}

#[expect(
    clippy::too_many_lines,
    reason = "streams all 17 redb MVCC tables directly to a buffered CRC32-verified file without RAM cloning"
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
    let mut w = BufferedHashingWriter::new(file);
    w.write_all(&SNAP_MAGIC)?;
    w.write_all(&SNAP_VERSION.to_be_bytes())?;
    write_u64(&mut w, base_slot)?;

    // Tag 1: ACTORS_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(ACTORS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[1])?;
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
        w.write_all(&[2])?;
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
        w.write_all(&[3])?;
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
        w.write_all(&[4])?;
        write_u64(&mut w, exp)?;
        write_bytes(&mut w, rkey.as_bytes())?;
        w.write_all(&[v.value()])?;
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
        w.write_all(&[5])?;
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
        w.write_all(&[6])?;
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
        w.write_all(&[7])?;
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
        w.write_all(&[8])?;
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
        w.write_all(&[9])?;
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
        w.write_all(&[10])?;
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
        w.write_all(&[11])?;
        write_bytes(&mut w, k.value().as_bytes())?;
        w.write_all(&v.value().to_be_bytes())?;
    }
    // Tag 12: SCHEDULES_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(SCHEDULES_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[12])?;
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
        w.write_all(&[13])?;
        write_u64(&mut w, run_ms)?;
        write_bytes(&mut w, sid.as_bytes())?;
        w.write_all(&[v.value()])?;
    }
    // Tag 14: DIRTY_KEYS_TABLE (&str -> u8)
    for row in rtx
        .open_table(DIRTY_KEYS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[14])?;
        write_bytes(&mut w, k.value().as_bytes())?;
        w.write_all(&[v.value()])?;
    }
    // Tag 15: METADATA_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(METADATA_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[15])?;
        write_bytes(&mut w, k.value().as_bytes())?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 16: SPLIT_STAGING_TABLE ((u64, u32) -> &[u8])
    for row in rtx
        .open_table(SPLIT_STAGING_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (tid, idx) = k.value();
        w.write_all(&[16])?;
        write_u64(&mut w, tid)?;
        write_u32(&mut w, idx)?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 17: DOMAIN_OPS_AGE_TABLE ((u64, &str) -> &str)
    for row in rtx
        .open_table(DOMAIN_OPS_AGE_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (seq, op_key) = k.value();
        w.write_all(&[17])?;
        write_u64(&mut w, seq)?;
        write_bytes(&mut w, op_key.as_bytes())?;
        write_bytes(&mut w, v.value().as_bytes())?;
    }
    // Tag 18: KV_DATA_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(KV_DATA_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[18])?;
        write_bytes(&mut w, k.value().as_bytes())?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 19: META_KV_LOGICAL_MS_KEY (u64) — preserves replicated monotonic KV logical clock
    // across leader catch-up snapshots and archive PITR restores (K04).
    if let Some(logical_ms) = rtx
        .open_table(META_TABLE)
        .map_err(|e| e.to_string())?
        .get(META_KV_LOGICAL_MS_KEY)
        .map_err(|e| e.to_string())?
        .map(|v| v.value())
        && logical_ms > 0
    {
        w.write_all(&[19])?;
        write_u64(&mut w, logical_ms)?;
    }

    w.finish_with_crc()?;
    let total_bytes = fs::metadata(path).map_err(|e| e.to_string())?.len();
    Ok((base_slot, total_bytes))
}

struct HashingReader<R> {
    inner: R,
    hasher: Crc32Hasher,
}

impl<R: Read> HashingReader<R> {
    const fn new(inner: R, initial: Crc32Hasher) -> Self {
        Self {
            inner,
            hasher: initial,
        }
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

fn skip_bytes<R: Read>(r: &mut R) -> Result<(), String> {
    let len =
        usize::try_from(read_u32(r)?).map_err(|_| String::from("snapshot length overflow"))?;
    if len > MAX_SNAP_FIELD_BYTES {
        return Err(format!(
            "snapshot field length {len} exceeds maximum {MAX_SNAP_FIELD_BYTES}"
        ));
    }
    let mut rem = len;
    let mut scratch = [0_u8; 4096];
    while rem > 0 {
        let chunk = rem.min(scratch.len());
        r.read_exact(&mut scratch[..chunk])
            .map_err(|e| e.to_string())?;
        rem -= chunk;
    }
    Ok(())
}

fn validate_mvcc_records<R: Read>(r: &mut R, allow_meta_tags: bool) -> Result<(), String> {
    while let Some(tag) = read_u8(r)? {
        match tag {
            1 | 3 | 6 | 7 | 12 | 18 => {
                skip_bytes(r)?;
                skip_bytes(r)?;
            }
            2 | 8 | 9 => {
                skip_bytes(r)?;
                let _ = read_u64(r)?;
                skip_bytes(r)?;
            }
            4 | 13 => {
                let _ = read_u64(r)?;
                skip_bytes(r)?;
                let _ = read_u8(r)?.ok_or_else(|| String::from("truncated flag byte"))?;
            }
            5 => {
                skip_bytes(r)?;
                let _ = read_u64(r)?;
                let _ = read_u64(r)?;
                skip_bytes(r)?;
            }
            10 => {
                skip_bytes(r)?;
                skip_bytes(r)?;
                skip_bytes(r)?;
            }
            11 => {
                skip_bytes(r)?;
                let _ = read_i64(r)?;
            }
            14 => {
                skip_bytes(r)?;
                let _ = read_u8(r)?.ok_or_else(|| String::from("truncated dirty byte"))?;
            }
            15 if allow_meta_tags => {
                skip_bytes(r)?;
                skip_bytes(r)?;
            }
            16 if allow_meta_tags => {
                let _ = read_u64(r)?;
                let _ = read_u32(r)?;
                skip_bytes(r)?;
            }
            17 => {
                let _ = read_u64(r)?;
                skip_bytes(r)?;
                skip_bytes(r)?;
            }
            19 => {
                let _ = read_u64(r)?;
            }
            other => return Err(format!("unknown snapshot table tag {other}")),
        }
    }
    Ok(())
}

fn verify_snapshot_file_and_header(path: &Path) -> Result<(u64, u64), String> {
    let total_len = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if total_len < 14 {
        return Err(String::from("truncated redb snapshot header"));
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut r = BufReader::with_capacity(64 * 1024, file);
    let mut header = [0_u8; 14];
    r.read_exact(&mut header).map_err(|e| e.to_string())?;
    if header[..4] != SNAP_MAGIC {
        return Err(String::from("invalid redb snapshot magic"));
    }
    let ver = u16::from_be_bytes([header[4], header[5]]);
    let snap_slot = u64::from_be_bytes([
        header[6], header[7], header[8], header[9], header[10], header[11], header[12], header[13],
    ]);
    let body_len = match ver {
        SNAP_VERSION_V1 => {
            let blen = total_len - 14;
            let mut limited = r.take(blen);
            validate_mvcc_records(&mut limited, true)?;
            blen
        }
        SNAP_VERSION => {
            if total_len < 18 {
                return Err(String::from("truncated redb v2 snapshot CRC trailer"));
            }
            let blen = total_len - 18;
            let mut hasher = Crc32Hasher::new();
            hasher.update(&header);
            // Single sequential pass validates BOTH exact record framing AND IEEE CRC32
            // using 256 KiB buffered reads so Crc32Hasher runs on large contiguous blocks.
            let mut inner_file = r.into_inner();
            inner_file
                .seek(SeekFrom::Start(14))
                .map_err(|e| e.to_string())?;
            let mut buf_hashing = BufReader::with_capacity(
                256 * 1024,
                HashingReader::new((&mut inner_file).take(blen), hasher),
            );
            validate_mvcc_records(&mut buf_hashing, true)?;
            let actual_crc = buf_hashing.into_inner().hasher.finalize();
            let mut crc_b = [0_u8; 4];
            inner_file
                .read_exact(&mut crc_b)
                .map_err(|e| e.to_string())?;
            let expected = u32::from_be_bytes(crc_b);
            if actual_crc != expected {
                return Err(String::from("redb snapshot CRC32 mismatch"));
            }
            blen
        }
        other => return Err(format!("unsupported redb snapshot version {other}")),
    };
    Ok((snap_slot, body_len))
}

#[expect(
    clippy::too_many_lines,
    reason = "atomically replaces all 17 redb tables from a CRC32-verified MVCC snapshot stream"
)]
fn load_mvcc_from_file(db: &Database, path: &Path, expected_base_slot: u64) -> Result<(), String> {
    let (snap_slot, body_len) = verify_snapshot_file_and_header(path)?;
    let final_slot = snap_slot.max(expected_base_slot);

    let wtx = db.begin_write().map_err(|e| e.to_string())?;
    let existing_applied = {
        let meta = wtx.open_table(META_TABLE).map_err(|e| e.to_string())?;
        meta.get(META_APPLIED_SLOT_KEY)
            .map_err(|e| e.to_string())?
            .map_or(0, |v| v.value())
    };
    if final_slot < existing_applied {
        return Err(format!(
            "refusing to regress redb applied_slot from {existing_applied} to {final_slot}"
        ));
    }

    let mut file = File::open(path).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(14)).map_err(|e| e.to_string())?;
    let mut r = BufReader::with_capacity(64 * 1024, file.take(body_len));

    // Clear existing tables cleanly ONLY AFTER full CRC32 + structural validation succeeded.
    let _ = wtx.delete_table(ACTORS_TABLE);
    let _ = wtx.delete_table(INBOX_TABLE);
    let _ = wtx.delete_table(RECEIPTS_TABLE);
    let _ = wtx.delete_table(RECEIPT_EXPIRY_TABLE);
    let _ = wtx.delete_table(OUTBOX_TABLE);
    let _ = wtx.delete_table(DOMAIN_OPS_TABLE);
    let _ = wtx.delete_table(DOMAIN_OPS_AGE_TABLE);
    let _ = wtx.delete_table(STREAMS_META_TABLE);
    let _ = wtx.delete_table(STREAMS_EVENTS_TABLE);
    let _ = wtx.delete_table(CHECKPOINTS_TABLE);
    let _ = wtx.delete_table(SUBSCRIPTIONS_TABLE);
    let _ = wtx.delete_table(SOURCE_OFFSETS_TABLE);
    let _ = wtx.delete_table(SCHEDULES_TABLE);
    let _ = wtx.delete_table(TIMERS_INDEX_TABLE);
    let _ = wtx.delete_table(DIRTY_KEYS_TABLE);
    let _ = wtx.delete_table(METADATA_TABLE);
    let _ = wtx.delete_table(SPLIT_STAGING_TABLE);
    let _ = wtx.delete_table(KV_DATA_TABLE);

    let mut max_domain_op_seq = 0_u64;
    let mut snap_kv_logical_ms = 0_u64;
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
        let mut t_ops_age = wtx
            .open_table(DOMAIN_OPS_AGE_TABLE)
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
        let mut t_staging = wtx
            .open_table(SPLIT_STAGING_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_kv = wtx.open_table(KV_DATA_TABLE).map_err(|e| e.to_string())?;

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
                16 => {
                    let tid = read_u64(&mut r)?;
                    let idx = read_u32(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_staging
                        .insert((tid, idx), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                17 => {
                    let seq = read_u64(&mut r)?;
                    let op_key = read_string(&mut r)?;
                    let addr = read_string(&mut r)?;
                    max_domain_op_seq = max_domain_op_seq.max(seq);
                    t_ops_age
                        .insert((seq, op_key.as_str()), addr.as_str())
                        .map_err(|e| e.to_string())?;
                }
                18 => {
                    let k = read_string(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_kv.insert(k.as_str(), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                19 => {
                    snap_kv_logical_ms = snap_kv_logical_ms.max(read_u64(&mut r)?);
                }
                other => return Err(format!("unknown snapshot table tag {other}")),
            }
        }
    }
    {
        let mut meta = wtx.open_table(META_TABLE).map_err(|e| e.to_string())?;
        meta.insert(META_APPLIED_SLOT_KEY, final_slot)
            .map_err(|e| e.to_string())?;
        if max_domain_op_seq > 0 {
            let cur_seq = meta
                .get(META_NEXT_DOMAIN_OP_SEQ_KEY)
                .map_err(|e| e.to_string())?
                .map_or(0, |v| v.value());
            if max_domain_op_seq > cur_seq {
                meta.insert(META_NEXT_DOMAIN_OP_SEQ_KEY, max_domain_op_seq)
                    .map_err(|e| e.to_string())?;
            }
        }
        if snap_kv_logical_ms > 0 {
            let cur_kv_ms = meta
                .get(META_KV_LOGICAL_MS_KEY)
                .map_err(|e| e.to_string())?
                .map_or(0, |v| v.value());
            if snap_kv_logical_ms > cur_kv_ms {
                meta.insert(META_KV_LOGICAL_MS_KEY, snap_kv_logical_ms)
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    wtx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

fn apply_metadata_entry(
    wtx: &redb::WriteTransaction,
    payload: &[u8],
) -> Result<MetadataReply, OpaqueApplyError> {
    let op = match serde_json::from_slice::<MetadataOp>(payload) {
        Ok(op) => op,
        Err(err) => return Ok(MetadataReply::Err(format!("corrupt MetadataOp: {err}"))),
    };
    let mut state = {
        let tbl = wtx
            .open_table(METADATA_TABLE)
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        match tbl
            .get(META_STATE_KEY)
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?
        {
            Some(raw) => match serde_json::from_slice::<MetadataState>(raw.value()) {
                Ok(st) => st,
                Err(err) => {
                    return Ok(MetadataReply::Err(format!("corrupt MetadataState: {err}")));
                }
            },
            None => MetadataState::default(),
        }
    };
    let reply = apply_metadata_op(&mut state, op);
    if !matches!(reply, MetadataReply::Err(_)) {
        let bytes = serde_json::to_vec(&state)
            .map_err(|e| OpaqueApplyError::Storage(format!("encode MetadataState: {e}")))?;
        let mut tbl = wtx
            .open_table(METADATA_TABLE)
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
        let _ = tbl
            .insert(META_STATE_KEY, bytes.as_slice())
            .map_err(|e| OpaqueApplyError::Storage(e.to_string()))?;
    }
    Ok(reply)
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
    // Scope domain-op uniqueness to owning actor addresses inside [range_lo, range_hi),
    // eliminating 2^N cloning across repeated splits while preserving legacy unattributed keys.
    let mut domain_op_owners: BTreeMap<String, (u64, String)> = BTreeMap::new();
    for row in rtx
        .open_table(DOMAIN_OPS_AGE_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (seq, op_key) = k.value();
        domain_op_owners.insert(op_key.to_owned(), (seq, v.value().to_owned()));
    }
    for row in rtx
        .open_table(DOMAIN_OPS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let op_key = k.value();
        let owner_info = domain_op_owners.get(op_key);
        let in_range = owner_info.is_none_or(|(_, addr)| {
            addr.is_empty() || range_contains(range_lo, range_hi, addr.as_bytes())
        });
        if in_range {
            out.push(6);
            write_bytes_vec(&mut out, op_key.as_bytes())?;
            write_bytes_vec(&mut out, v.value())?;
            if let Some((seq, addr)) = owner_info {
                out.push(17);
                write_u64_vec(&mut out, *seq);
                write_bytes_vec(&mut out, op_key.as_bytes())?;
                write_bytes_vec(&mut out, addr.as_bytes())?;
            }
        }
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
    for row in rtx
        .open_table(KV_DATA_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        if range_contains(range_lo, range_hi, k.value().as_bytes()) {
            out.push(18);
            write_bytes_vec(&mut out, k.value().as_bytes())?;
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    if let Some(logical_ms) = rtx
        .open_table(META_TABLE)
        .map_err(|e| e.to_string())?
        .get(META_KV_LOGICAL_MS_KEY)
        .map_err(|e| e.to_string())?
        .map(|v| v.value())
        && logical_ms > 0
    {
        out.push(19);
        write_u64_vec(&mut out, logical_ms);
    }

    let mut hasher = Crc32Hasher::new();
    hasher.update(&out);
    out.extend_from_slice(&hasher.finalize().to_be_bytes());
    Ok((base_slot, out))
}

/// Apply a framed MVCC key-range stream atomically inside an existing `WriteTransaction`.
///
/// Pre-validates header, CRC32 (v2), and every record BEFORE deleting or mutating any table,
/// so a corrupt or truncated stream can never wipe existing shard state.
#[expect(
    clippy::too_many_lines,
    reason = "materializes all 15 key-range data tables atomically inside a replicated WriteTransaction"
)]
pub(crate) fn apply_mvcc_stream_to_wtx(
    wtx: &redb::WriteTransaction,
    bytes: &[u8],
    replace_existing: bool,
) -> Result<(), String> {
    if bytes.len() < 14 {
        return Err(String::from("truncated range snapshot header"));
    }
    if bytes[..4] != SNAP_MAGIC {
        return Err(String::from("invalid range snapshot magic"));
    }
    let ver = u16::from_be_bytes([bytes[4], bytes[5]]);
    let body = match ver {
        SNAP_VERSION_V1 => &bytes[14..],
        SNAP_VERSION => {
            if bytes.len() < 18 {
                return Err(String::from("truncated range v2 snapshot CRC trailer"));
            }
            let payload_end = bytes.len() - 4;
            let expected = u32::from_be_bytes([
                bytes[payload_end],
                bytes[payload_end + 1],
                bytes[payload_end + 2],
                bytes[payload_end + 3],
            ]);
            let mut hasher = Crc32Hasher::new();
            hasher.update(&bytes[..payload_end]);
            if hasher.finalize() != expected {
                return Err(String::from("range snapshot CRC32 mismatch"));
            }
            &bytes[14..payload_end]
        }
        other => return Err(format!("unsupported range snapshot version {other}")),
    };

    // Pass 1: validate EVERY record before deleting or mutating any redb table!
    let mut check_cur = Cursor::new(body);
    validate_mvcc_records(&mut check_cur, false)?;

    // Pass 2: validated cleanly — safe to replace/insert.
    if replace_existing {
        let _ = wtx.delete_table(ACTORS_TABLE);
        let _ = wtx.delete_table(INBOX_TABLE);
        let _ = wtx.delete_table(RECEIPTS_TABLE);
        let _ = wtx.delete_table(RECEIPT_EXPIRY_TABLE);
        let _ = wtx.delete_table(OUTBOX_TABLE);
        let _ = wtx.delete_table(DOMAIN_OPS_TABLE);
        let _ = wtx.delete_table(DOMAIN_OPS_AGE_TABLE);
        let _ = wtx.delete_table(STREAMS_META_TABLE);
        let _ = wtx.delete_table(STREAMS_EVENTS_TABLE);
        let _ = wtx.delete_table(CHECKPOINTS_TABLE);
        let _ = wtx.delete_table(SUBSCRIPTIONS_TABLE);
        let _ = wtx.delete_table(SOURCE_OFFSETS_TABLE);
        let _ = wtx.delete_table(SCHEDULES_TABLE);
        let _ = wtx.delete_table(TIMERS_INDEX_TABLE);
        let _ = wtx.delete_table(DIRTY_KEYS_TABLE);
        let _ = wtx.delete_table(KV_DATA_TABLE);
    }

    let mut r = Cursor::new(body);
    let mut max_domain_op_seq = 0_u64;
    let mut range_kv_logical_ms = 0_u64;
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
        let mut t_ops_age = wtx
            .open_table(DOMAIN_OPS_AGE_TABLE)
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
        let mut t_kv = wtx.open_table(KV_DATA_TABLE).map_err(|e| e.to_string())?;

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
                    let incoming = read_i64(&mut r)?;
                    let cur = t_src
                        .get(k.as_str())
                        .map_err(|e| e.to_string())?
                        .map_or(i64::MIN, |v| v.value());
                    t_src
                        .insert(k.as_str(), cur.max(incoming))
                        .map_err(|e| e.to_string())?;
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
                17 => {
                    let seq = read_u64(&mut r)?;
                    let op_key = read_string(&mut r)?;
                    let addr = read_string(&mut r)?;
                    max_domain_op_seq = max_domain_op_seq.max(seq);
                    t_ops_age
                        .insert((seq, op_key.as_str()), addr.as_str())
                        .map_err(|e| e.to_string())?;
                }
                18 => {
                    let k = read_string(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_kv.insert(k.as_str(), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                19 => {
                    range_kv_logical_ms = range_kv_logical_ms.max(read_u64(&mut r)?);
                }
                other => return Err(format!("unknown range snapshot table tag {other}")),
            }
        }
    }
    if max_domain_op_seq > 0 || range_kv_logical_ms > 0 {
        let mut meta = wtx.open_table(META_TABLE).map_err(|e| e.to_string())?;
        if max_domain_op_seq > 0 {
            let cur_seq = meta
                .get(META_NEXT_DOMAIN_OP_SEQ_KEY)
                .map_err(|e| e.to_string())?
                .map_or(0, |v| v.value());
            if max_domain_op_seq > cur_seq {
                meta.insert(META_NEXT_DOMAIN_OP_SEQ_KEY, max_domain_op_seq)
                    .map_err(|e| e.to_string())?;
            }
        }
        if range_kv_logical_ms > 0 {
            let cur_kv_ms = meta
                .get(META_KV_LOGICAL_MS_KEY)
                .map_err(|e| e.to_string())?
                .map_or(0, |v| v.value());
            if range_kv_logical_ms > cur_kv_ms {
                meta.insert(META_KV_LOGICAL_MS_KEY, range_kv_logical_ms)
                    .map_err(|e| e.to_string())?;
            }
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

    // Prune migrated address-scoped domain_ops so repeated splits never accumulate duplicates.
    let domain_op_keys: Vec<(u64, String)> = {
        let tbl = wtx
            .open_table(DOMAIN_OPS_AGE_TABLE)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let (k, v) = row.map_err(|e| e.to_string())?;
            let addr = v.value();
            if !addr.is_empty() && range_contains(range_lo, range_hi, addr.as_bytes()) {
                let (seq, op_key) = k.value();
                out.push((seq, op_key.to_owned()));
            }
        }
        out
    };
    {
        let mut age_tbl = wtx
            .open_table(DOMAIN_OPS_AGE_TABLE)
            .map_err(|e| e.to_string())?;
        let mut ops_tbl = wtx
            .open_table(DOMAIN_OPS_TABLE)
            .map_err(|e| e.to_string())?;
        for (seq, op_key) in &domain_op_keys {
            let _ = age_tbl.remove((*seq, op_key.as_str()));
            if ops_tbl
                .remove(op_key.as_str())
                .map_err(|e| e.to_string())?
                .is_some()
            {
                removed += 1;
            }
        }
    }

    let kv_keys: Vec<String> = {
        let tbl = wtx.open_table(KV_DATA_TABLE).map_err(|e| e.to_string())?;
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
        let mut tbl = wtx.open_table(KV_DATA_TABLE).map_err(|e| e.to_string())?;
        for k in &kv_keys {
            if tbl.remove(k.as_str()).map_err(|e| e.to_string())?.is_some() {
                removed += 1;
            }
        }
    }

    Ok(removed)
}
