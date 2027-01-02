//! Replicated sharded [`KeyValueStore`] implementation ([`ClusterKvStore`]) backed by
//! [`ClusterDurableHost`] (`K04`–`K07`).
//!
//! # Contract Summary (`K01`–`K06`)
//! - **Single-key atomicity**: `get`, `get_versioned`, `set`, `delete`, `compare_and_set`, and
//!   `compare_and_delete` execute linearly through the owning shard's Multi-Paxos majority
//!   (writes) or quorum `ReadIndex` (reads).
//! - **Monotonic high-water versions**: deleting or expiring a key leaves a persisted version
//!   tombstone so re-creation strictly increases `Version` (`VersionResetPolicy::MonotonicAcrossDelete`).
//! - **Logical-clock TTL**: expiration evaluates against `max(caller_now_ms, shard_logical_ms)`
//!   persisted across snapshots, PITR restores, splits, and merges; optional
//!   [`ClusterKvConfig::max_backward_clock_skew`] explicitly rejects callers lagging past bound.
//! - **Ordered prefix scan**: returns live entries in strictly ascending lexicographic order
//!   with opaque versioned cursors (`"rkvc1:..."`) and zero silent truncation across empty
//!   expired pages or shard `split`/`merge` transitions.

use std::collections::BTreeMap;
use std::time::Duration;

use relega_storage::{
    BackendErrorKind, CasExpected, CasOutcome, Clock, KeyValueStore, ScanPage, StorageError,
    StoredValue, SystemClock, Version,
};
use serde::{Deserialize, Serialize};

use crate::host::ClusterDurableHost;

const CURSOR_PREFIX: &str = "rkvc1:";
const CURSOR_VERSION: u16 = 1;

/// Behavior of [`ClusterKvStore::scan`] when Metadata Shard 0 changes shard topology
/// (`split_shard` or `merge_shards`) between consecutive cursor pages (`K05`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorTopologyPolicy {
    /// Seamlessly continue strictly after `last_key` across the refreshed contiguous range
    /// routing table with zero duplicates, skips, or silent truncation (default per `K01`).
    #[default]
    ResumeAcrossSplitMerge,
    /// Explicitly invalidate any in-flight cursor when `routing_table.version` advances,
    /// returning `StorageError::Backend { kind: Busy, .. }` so callers restart from `None`.
    InvalidateOnTopologyChange,
}

/// Configuration for [`ClusterKvStore`] TTL clock-skew enforcement and prefix-scan cursors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClusterKvConfig {
    /// Optional maximum tolerated backward wall-clock lag relative to a shard's replicated
    /// `META_KV_LOGICAL_MS_KEY` floor (`K04`).
    ///
    /// - `None` (default): monotonically clamps lagging caller timestamps to the shard floor
    ///   so expired entries never resurrect after failover.
    /// - `Some(bound)`: explicitly rejects operations when `shard_floor - caller_now > bound`
    ///   with `StorageError::Backend { kind: Unavailable, .. }`.
    pub max_backward_clock_skew: Option<Duration>,
    /// Policy governing cursor continuation across online shard `split`/`merge` (`K05`).
    pub cursor_topology_policy: CursorTopologyPolicy,
}

impl ClusterKvConfig {
    /// Construct default configuration (monotonic floor clamping + seamless split/merge resume).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_backward_clock_skew: None,
            cursor_topology_policy: CursorTopologyPolicy::ResumeAcrossSplitMerge,
        }
    }

    /// Enforce an explicit upper bound on backward caller clock lag (`K04`).
    #[must_use]
    pub const fn with_max_backward_clock_skew(mut self, max_skew: Duration) -> Self {
        self.max_backward_clock_skew = Some(max_skew);
        self
    }

    /// Select how prefix-scan cursors react to live shard `split`/`merge` (`K05`).
    #[must_use]
    pub const fn with_cursor_topology_policy(mut self, policy: CursorTopologyPolicy) -> Self {
        self.cursor_topology_policy = policy;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ClusterScanCursor {
    v: u16,
    prefix: String,
    last_key: String,
    routing_version: u64,
}

fn encode_cursor(
    prefix: &str,
    last_key: &str,
    routing_version: u64,
) -> Result<String, StorageError> {
    let payload = serde_json::to_vec(&ClusterScanCursor {
        v: CURSOR_VERSION,
        prefix: prefix.to_owned(),
        last_key: last_key.to_owned(),
        routing_version,
    })
    .map_err(|e| StorageError::backend(BackendErrorKind::Io, format!("encode cursor: {e}")))?;
    let mut hex = String::with_capacity(CURSOR_PREFIX.len() + payload.len() * 2);
    hex.push_str(CURSOR_PREFIX);
    for byte in payload {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        hex.push(HEX[(byte >> 4) as usize] as char);
        hex.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(hex)
}

fn decode_cursor(raw: &str, expected_prefix: &str) -> Result<ClusterScanCursor, StorageError> {
    let Some(hex) = raw.strip_prefix(CURSOR_PREFIX) else {
        return Err(StorageError::InvalidKey);
    };
    if !hex.len().is_multiple_of(2) {
        return Err(StorageError::InvalidKey);
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    let raw_bytes = hex.as_bytes();
    let (pairs, remainder) = raw_bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(StorageError::InvalidKey);
    }
    for pair in pairs {
        let hi = decode_hex_nibble(pair[0]).ok_or(StorageError::InvalidKey)?;
        let lo = decode_hex_nibble(pair[1]).ok_or(StorageError::InvalidKey)?;
        bytes.push((hi << 4) | lo);
    }
    let cursor: ClusterScanCursor =
        serde_json::from_slice(&bytes).map_err(|_| StorageError::InvalidKey)?;
    if cursor.v != CURSOR_VERSION || cursor.prefix != expected_prefix {
        return Err(StorageError::InvalidKey);
    }
    Ok(cursor)
}

const fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Compute the exclusive upper bound for keys starting with `prefix` (or `None` if all `0xFF`).
fn prefix_upper_bound(prefix: &[u8]) -> Option<Vec<u8>> {
    if prefix.is_empty() {
        return None;
    }
    let mut upper = prefix.to_vec();
    for idx in (0..upper.len()).rev() {
        if upper[idx] < u8::MAX {
            upper[idx] += 1;
            upper.truncate(idx + 1);
            return Some(upper);
        }
    }
    None
}

/// True when shard range `[range_lo, range_hi)` overlaps scan interval `[scan_lo, scan_hi)`.
fn shard_overlaps_scan(
    range_lo: &[u8],
    range_hi: &[u8],
    scan_lo: &[u8],
    scan_hi: Option<&[u8]>,
) -> bool {
    if !range_hi.is_empty() && range_hi <= scan_lo {
        return false;
    }
    if let Some(hi) = scan_hi
        && !range_lo.is_empty()
        && range_lo >= hi
    {
        return false;
    }
    true
}

/// Replicated sharded [`KeyValueStore`] over [`ClusterDurableHost`] (`K04`–`K07`).
#[derive(Clone, Debug)]
pub struct ClusterKvStore<C = SystemClock> {
    host: ClusterDurableHost<C>,
    config: ClusterKvConfig,
}

impl<C: Clock> ClusterKvStore<C> {
    /// Wrap `host` with default [`ClusterKvConfig`].
    #[must_use]
    pub const fn new(host: ClusterDurableHost<C>) -> Self {
        Self {
            host,
            config: ClusterKvConfig::new(),
        }
    }

    /// Wrap `host` with explicit [`ClusterKvConfig`].
    #[must_use]
    pub const fn with_config(host: ClusterDurableHost<C>, config: ClusterKvConfig) -> Self {
        Self { host, config }
    }

    /// Borrow the underlying [`ClusterDurableHost`].
    #[must_use]
    pub const fn host(&self) -> &ClusterDurableHost<C> {
        &self.host
    }

    /// Return the active [`ClusterKvConfig`].
    #[must_use]
    pub const fn config(&self) -> ClusterKvConfig {
        self.config
    }
}

impl<C: Clock + Clone + 'static> KeyValueStore for ClusterKvStore<C> {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(self.get_versioned(key).await?.map(|sv| sv.value))
    }

    async fn get_versioned(&self, key: &str) -> Result<Option<StoredValue>, StorageError> {
        self.host
            .kv_get_versioned_with_skew(key, self.config.max_backward_clock_skew)
            .await
    }

    async fn set(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> Result<Version, StorageError> {
        self.host
            .kv_put_with_ttl(
                key,
                value.to_vec(),
                ttl,
                self.config.max_backward_clock_skew,
            )
            .await
    }

    async fn delete(&self, key: &str) -> Result<bool, StorageError> {
        self.host
            .kv_delete_with_skew(key, self.config.max_backward_clock_skew)
            .await
    }

    async fn compare_and_delete(&self, key: &str, expected: Version) -> Result<bool, StorageError> {
        self.host
            .kv_compare_and_delete_with_skew(key, expected, self.config.max_backward_clock_skew)
            .await
    }

    async fn compare_and_set(
        &self,
        key: &str,
        expected: CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> Result<CasOutcome, StorageError> {
        self.host
            .kv_compare_and_set_with_ttl(
                key,
                expected,
                next.to_vec(),
                ttl,
                self.config.max_backward_clock_skew,
            )
            .await
    }

    async fn scan(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<ScanPage, StorageError> {
        if limit == 0 {
            return Err(StorageError::InvalidLimit);
        }
        if prefix.contains('\0') {
            return Err(StorageError::InvalidKey);
        }

        let decoded = cursor.map(|raw| decode_cursor(raw, prefix)).transpose()?;
        let (routing_version, shards) = self.host.ordered_shards_for_scan().await?;
        if let Some(ref cur) = decoded
            && self.config.cursor_topology_policy
                == CursorTopologyPolicy::InvalidateOnTopologyChange
            && cur.routing_version != routing_version
        {
            return Err(StorageError::backend(
                BackendErrorKind::Busy,
                format!(
                    "KV scan cursor invalidated by shard topology change (routing_version {} -> {}); restart scan from cursor = None",
                    cur.routing_version, routing_version
                ),
            ));
        }

        let after_key = decoded.as_ref().map(|c| c.last_key.as_str());
        let scan_lo = match after_key {
            Some(k) if k > prefix => k.as_bytes(),
            _ => prefix.as_bytes(),
        };
        let scan_hi = prefix_upper_bound(prefix.as_bytes());

        // Fast path for range-partitioned shards (Metadata Shard 0): disjoint ranges sorted
        // strictly ascending, OR static hash-sharded fallback (merges sorted keys across shards).
        let is_range_partitioned = routing_version > 0 || shards.len() == 1;
        if is_range_partitioned {
            self.scan_ordered_range_shards(
                prefix,
                after_key,
                limit,
                routing_version,
                &shards,
                scan_lo,
                scan_hi.as_deref(),
            )
            .await
        } else {
            self.scan_static_hash_shards(prefix, after_key, limit, &shards)
                .await
        }
    }
}

impl<C: Clock + Clone + 'static> ClusterKvStore<C> {
    #[expect(
        clippy::too_many_arguments,
        reason = "internal ordered range-shard scan driver avoiding redundant routing table fetches"
    )]
    async fn scan_ordered_range_shards(
        &self,
        prefix: &str,
        initial_after: Option<&str>,
        limit: usize,
        routing_version: u64,
        shards: &[(usize, Vec<u8>, Vec<u8>)],
        scan_lo: &[u8],
        scan_hi: Option<&[u8]>,
    ) -> Result<ScanPage, StorageError> {
        let mut collected: Vec<(String, Vec<u8>)> = Vec::with_capacity(limit.min(256));
        let mut cursor_pos: Option<String> = initial_after.map(str::to_owned);
        let mut more_available = false;

        for (sid, range_lo, range_hi) in shards {
            if !shard_overlaps_scan(range_lo, range_hi, scan_lo, scan_hi) {
                continue;
            }
            loop {
                // Request `remaining + 1` so we know definitively whether a live key follows this page.
                let needed = limit.saturating_sub(collected.len()).saturating_add(1);
                let (mut part, shard_has_more, last_scanned) = self
                    .host
                    .kv_scan_shard_page(
                        *sid,
                        prefix,
                        cursor_pos.as_deref(),
                        needed,
                        self.config.max_backward_clock_skew,
                    )
                    .await?;

                if let Some(last) = last_scanned {
                    cursor_pos = Some(last);
                }

                let target_after_part = collected.len().saturating_add(part.len());
                if target_after_part > limit {
                    let take = limit.saturating_sub(collected.len());
                    part.truncate(take);
                    collected.extend(part);
                    more_available = true;
                    break;
                }
                collected.extend(part);

                if collected.len() == limit && shard_has_more {
                    more_available = true;
                    break;
                }
                if !shard_has_more {
                    break;
                }
                // `shard_has_more == true` and `collected.len() < limit`: shard hit the per-RPC
                // raw-row cap while skipping expired/tombstoned keys — keep advancing `cursor_pos`
                // on the same shard so we never silently truncate!
            }
            if more_available {
                break;
            }
        }

        let next_cursor = if more_available {
            let resume_key = collected
                .last()
                .map(|(k, _)| k.as_str())
                .or(cursor_pos.as_deref());
            match resume_key {
                Some(k) => Some(encode_cursor(prefix, k, routing_version)?),
                None => None,
            }
        } else {
            None
        };

        Ok(ScanPage {
            entries: collected,
            next_cursor,
        })
    }

    async fn scan_static_hash_shards(
        &self,
        prefix: &str,
        initial_after: Option<&str>,
        limit: usize,
        shards: &[(usize, Vec<u8>, Vec<u8>)],
    ) -> Result<ScanPage, StorageError> {
        let mut merged: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let needed = limit.saturating_add(1);
        for (sid, _, _) in shards {
            let mut shard_cursor = initial_after.map(str::to_owned);
            let mut shard_collected = 0_usize;
            loop {
                let want = needed.saturating_sub(shard_collected).max(1);
                let (part, shard_has_more, last_scanned) = self
                    .host
                    .kv_scan_shard_page(
                        *sid,
                        prefix,
                        shard_cursor.as_deref(),
                        want,
                        self.config.max_backward_clock_skew,
                    )
                    .await?;
                shard_collected = shard_collected.saturating_add(part.len());
                for (k, v) in part {
                    merged.insert(k, v);
                }
                if shard_collected >= needed || !shard_has_more {
                    break;
                }
                if let Some(last) = last_scanned {
                    shard_cursor = Some(last);
                } else {
                    break;
                }
            }
        }
        let mut entries: Vec<(String, Vec<u8>)> = merged.into_iter().collect();
        let has_more = entries.len() > limit;
        if has_more {
            entries.truncate(limit);
        }
        let next_cursor = if has_more {
            entries
                .last()
                .map(|(k, _)| encode_cursor(prefix, k, 0))
                .transpose()?
        } else {
            None
        };
        Ok(ScanPage {
            entries,
            next_cursor,
        })
    }
}
