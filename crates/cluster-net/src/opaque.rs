//! External materialized state-engine hook for Bifrost-style replicated logs.
//!
//! Keeps `relega-cluster-net` strictly decoupled from concrete embedded storage crates
//! (such as `redb` or `relega-storage`) while allowing higher-level crates like
//! `relega-cluster-store` to:
//! - deterministically materialize committed `Command::OpaqueLog` batches in exact log slot
//!   order inside a single local ACID transaction,
//! - serve linearizable quorum `ReadIndex` queries directly from local MVCC snapshots
//!   with zero consensus WAL writes and zero `fsync`, and
//! - stream multi-megabyte shard snapshots in bounded chunks without hitting RAM limits.

use std::fmt;

use thiserror::Error;

/// Errors returned by [`OpaqueStateEngine::apply_batch`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum OpaqueApplyError {
    /// Committed consensus slot skipped past the materialized engine's `applied_slot`,
    /// requiring an MVCC opaque snapshot install before further log replay.
    #[error("opaque state slot gap: expected {expected}, got {got}")]
    SlotGap {
        /// Next contiguous slot expected (`applied_slot + 1`).
        expected: u64,
        /// Incoming consensus slot.
        got: u64,
    },
    /// Underlying storage engine failure (`ENOSPC`, I/O error, commit failure); callers
    /// MUST halt the shard replica instead of skipping the committed slot.
    #[error("opaque storage apply error: {0}")]
    Storage(String),
}

/// Errors returned by [`OpaqueStateEngine::query`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum OpaqueQueryError {
    /// Local materialized engine has not yet caught up to the `ReadIndex` barrier `required`.
    #[error("opaque state behind read barrier: applied={applied}, required={required}")]
    Behind {
        /// Highest slot currently materialized locally.
        applied: u64,
        /// Linearizable `ReadIndex` barrier slot required for this query.
        required: u64,
    },
    /// Query decoding or storage error.
    #[error("opaque storage query error: {0}")]
    Storage(String),
}

/// One streamed chunk of an external materialized shard snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpaqueSnapshotChunk {
    /// Sender-scoped snapshot transfer identifier.
    pub snapshot_id: u64,
    /// Committed consensus slot captured by this MVCC snapshot.
    pub base_slot: u64,
    /// Byte offset of `data` inside the snapshot stream.
    pub offset: u64,
    /// Total serialized byte length of the snapshot stream.
    pub total_bytes: u64,
    /// Raw chunk payload bytes.
    pub data: Vec<u8>,
    /// True for the final chunk completing the snapshot transfer.
    pub is_last: bool,
}

/// One committed consensus slot and its ordered `(namespace, payload)` opaque entries.
pub type OpaqueSlotBatch = (u64, Vec<(u64, Vec<u8>)>);

/// Deterministic application state engine materialized from committed
/// [`relega_cluster::Command::OpaqueLog`] entries.
pub trait OpaqueStateEngine: Send + Sync + fmt::Debug {
    /// Apply one or more committed opaque entries from consensus `slot` atomically in
    /// order, returning one serialized reply payload per input entry.
    ///
    /// Implementations MUST:
    /// - be idempotent when replayed on crash recovery (`slot <= applied_slot`),
    /// - return [`OpaqueApplyError::SlotGap`] when `slot > applied_slot + 1`,
    /// - advance `applied_slot` even when `entries` is empty (for example `Barrier` or
    ///   reconfiguration slots) so slot contiguity holds without false gaps, and
    /// - return [`OpaqueApplyError::Storage`] on any unrecoverable storage/commit failure.
    fn apply_batch(
        &self,
        shard: usize,
        slot: u64,
        entries: &[(u64, &[u8])],
    ) -> Result<Vec<Vec<u8>>, OpaqueApplyError>;

    /// Apply multiple consecutive committed consensus slots atomically in order.
    ///
    /// Default implementation delegates to [`Self::apply_batch`] per slot. Storage engines
    /// such as `RedbShardStore` override this to materialize an entire burst `[s..=s+k]`
    /// inside a single ACID `WriteTransaction`.
    fn apply_slots_batch(
        &self,
        shard: usize,
        slots: &[OpaqueSlotBatch],
    ) -> Result<Vec<Vec<Vec<u8>>>, OpaqueApplyError> {
        let mut out = Vec::with_capacity(slots.len());
        for (slot, entries) in slots {
            let refs: Vec<(u64, &[u8])> = entries
                .iter()
                .map(|(ns, payload)| (*ns, payload.as_slice()))
                .collect();
            out.push(self.apply_batch(shard, *slot, &refs)?);
        }
        Ok(out)
    }

    /// Execute a read-only query against `shard` after quorum `ReadIndex` has confirmed
    /// that local state must be at least `at_slot`.
    ///
    /// Returns [`OpaqueQueryError::Behind`] if local `applied_slot(shard) < at_slot`.
    fn query(
        &self,
        shard: usize,
        at_slot: u64,
        request: &[u8],
    ) -> Result<Vec<u8>, OpaqueQueryError>;

    /// Highest consensus log slot durably materialized for `shard`.
    fn applied_slot(&self, shard: usize) -> u64;

    /// Whether applying up to `final_slot` on `shard` skips synchronous disk `fsync`
    /// (for example `WalBackedCheckpoint` between periodic checkpoints) and can run inline
    /// on the shard applier task without `spawn_blocking` pool handoff.
    fn apply_is_nonblocking(&self, shard: usize, final_slot: u64) -> bool {
        let _ = (shard, final_slot);
        false
    }

    /// Flush a durable storage checkpoint for `shard` before Paxos WAL compaction discards
    /// committed slots up to the returned `checkpointed_slot`.
    fn checkpoint(&self, shard: usize) -> Result<u64, String> {
        Ok(self.applied_slot(shard))
    }

    /// Dynamically mount `shard` at runtime (used by multi-host online shard split RPCs).
    fn mount_shard_runtime(&self, shard: usize) -> Result<(), String> {
        let _ = shard;
        Err(String::from("runtime shard mount not supported"))
    }

    /// Dynamically unmount `shard` at runtime (used by multi-host online shard merge/abort RPCs).
    fn unmount_shard_runtime(&self, shard: usize) -> Result<(), String> {
        let _ = shard;
        Err(String::from("runtime shard unmount not supported"))
    }

    /// Export a consistent MVCC slice of `[range_lo, range_hi)` on `shard` into bounded chunks.
    fn export_key_range(
        &self,
        shard: usize,
        range_lo: &[u8],
        range_hi: &[u8],
        chunk_bytes: usize,
    ) -> Result<(u64, Vec<Vec<u8>>), String> {
        let _ = (shard, range_lo, range_hi, chunk_bytes);
        Err(String::from("key-range MVCC export not supported"))
    }

    /// Export one bounded streaming chunk of an MVCC snapshot for `shard` starting at `offset`.
    fn export_snapshot_chunk(
        &self,
        shard: usize,
        snapshot_id: u64,
        offset: u64,
        max_bytes: usize,
    ) -> Result<OpaqueSnapshotChunk, String> {
        let _ = (shard, snapshot_id, offset, max_bytes);
        Err(String::from(
            "streaming opaque snapshot export not supported",
        ))
    }

    /// Install one streamed chunk of an MVCC snapshot for `shard`, committing atomically
    /// when `chunk.is_last` is `true`.
    fn install_snapshot_chunk(
        &self,
        shard: usize,
        chunk: &OpaqueSnapshotChunk,
    ) -> Result<(), String> {
        let _ = (shard, chunk);
        Err(String::from(
            "streaming opaque snapshot install not supported",
        ))
    }

    /// Optional Prometheus text exposition fragment (`# HELP` / `# TYPE` / samples) describing
    /// storage-engine metrics such as `redb` apply latency, checkpoints, splits, and archive uploads.
    fn prometheus_metrics_fragment(&self) -> String {
        String::new()
    }
}
