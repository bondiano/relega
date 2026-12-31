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

/// Deterministic application state engine materialized from committed
/// [`relega_cluster::Command::OpaqueLog`] entries.
pub trait OpaqueStateEngine: Send + Sync + fmt::Debug {
    /// Apply one or more committed opaque entries from consensus `slot` atomically in
    /// order, returning one serialized reply payload per input entry.
    ///
    /// Implementations MUST be idempotent when replayed on crash recovery (`slot <= applied_slot`).
    fn apply_batch(&self, shard: usize, slot: u64, entries: &[(u64, &[u8])]) -> Vec<Vec<u8>>;

    /// Execute a read-only query against `shard` after quorum `ReadIndex` has confirmed
    /// that local state is at least `at_slot`.
    fn query(&self, shard: usize, at_slot: u64, request: &[u8]) -> Result<Vec<u8>, String>;

    /// Highest consensus log slot durably materialized for `shard`.
    fn applied_slot(&self, shard: usize) -> u64;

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
}
