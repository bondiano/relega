//! Optional event sourcing, pure `evolve`-only replay, CRC32-verifiable multi-generation
//! checkpoints, and crash-safe guarded two-phase compaction.

use std::sync::{Mutex, PoisonError};

use relega_core::domain::Aggregate;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::durable::{DurableError, DurableHost, StreamCheckpoint, StreamEvent, SubscriptionPoll};

const CRC32_SLICE8: [[u32; 256]; 8] = {
    let mut tables = [[0_u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "loop index i is strictly in 0..256"
        )]
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320_u32 & mask);
            bit += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut t = 1;
    while t < 8 {
        let mut j = 0;
        while j < 256 {
            let prev = tables[t - 1][j];
            tables[t][j] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            j += 1;
        }
        t += 1;
    }
    tables
};

fn crc32_ieee_update(mut crc: u32, bytes: &[u8]) -> u32 {
    let (chunks, tail) = bytes.as_chunks::<8>();
    for &chunk in chunks {
        let lo = crc ^ u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let a =
            CRC32_SLICE8[7][(lo & 0xFF) as usize] ^ CRC32_SLICE8[6][((lo >> 8) & 0xFF) as usize];
        let b = CRC32_SLICE8[5][((lo >> 16) & 0xFF) as usize]
            ^ CRC32_SLICE8[4][((lo >> 24) & 0xFF) as usize];
        let c = CRC32_SLICE8[3][usize::from(chunk[4])] ^ CRC32_SLICE8[2][usize::from(chunk[5])];
        let d = CRC32_SLICE8[1][usize::from(chunk[6])] ^ CRC32_SLICE8[0][usize::from(chunk[7])];
        crc = (a ^ b) ^ (c ^ d);
    }
    for &byte in tail {
        crc = (crc >> 8) ^ CRC32_SLICE8[0][((crc ^ u32::from(byte)) & 0xFF) as usize];
    }
    crc
}

/// Compute standard IEEE 802.3 CRC32 (polynomial `0xEDB8_8320`) in pure safe Rust.
#[must_use]
pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    !crc32_ieee_update(0xFFFF_FFFF_u32, bytes)
}

/// Canonical per-address event stream identifier used for optional event sourcing.
#[must_use]
pub fn address_stream_id(address: &str) -> String {
    format!("es:{address}")
}

/// Atomic stream-revision precondition checked inside Transaction 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamRevisionGuard {
    /// Target per-address event stream identifier.
    pub stream_id: String,
    /// Exact stream revision expected before applying facts in this turn (`0` for empty stream).
    pub expected_revision: u64,
}

impl StreamRevisionGuard {
    /// Construct a revision guard for `stream_id` expecting `expected_revision`.
    pub fn new(stream_id: impl Into<String>, expected_revision: u64) -> Self {
        Self {
            stream_id: stream_id.into(),
            expected_revision,
        }
    }
}

/// Lifecycle phase of a persisted checkpoint generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CheckpointState {
    /// Written to durable storage before integrity verification and promotion.
    Staging,
    /// Verified and promoted as the primary checkpoint for replay and gap resynchronization.
    Active,
    /// Previously verified checkpoint retained for fallback if a newer generation is damaged.
    Superseded,
}

/// Verifiable stream checkpoint protected by an IEEE CRC32 over its metadata and snapshot bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedCheckpoint {
    /// Target stream identifier.
    pub stream_id: String,
    /// Strictly increasing checkpoint generation within `stream_id`.
    pub generation: u64,
    /// Stream position covered by `snapshot` (replay resumes at `position + 1`).
    pub position: u64,
    /// Application schema version of `snapshot`.
    pub schema_version: u32,
    /// Serialized aggregate state bytes.
    pub snapshot: Vec<u8>,
    /// IEEE CRC32 covering `(stream_id, position, schema_version, snapshot)`.
    pub crc32: u32,
    /// Current installation phase (`Staging`, `Active`, or `Superseded`).
    pub state: CheckpointState,
}

impl VerifiedCheckpoint {
    /// Compute the canonical integrity checksum for checkpoint metadata and payload.
    #[must_use]
    pub fn compute_crc32(
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: &[u8],
    ) -> u32 {
        let id_len = u32::try_from(stream_id.len()).unwrap_or(u32::MAX);
        let mut crc = 0xFFFF_FFFF_u32;
        crc = crc32_ieee_update(crc, &id_len.to_be_bytes());
        crc = crc32_ieee_update(crc, stream_id.as_bytes());
        crc = crc32_ieee_update(crc, &position.to_be_bytes());
        crc = crc32_ieee_update(crc, &schema_version.to_be_bytes());
        crc = crc32_ieee_update(crc, snapshot);
        !crc
    }

    /// Construct a [`VerifiedCheckpoint`] with a freshly computed CRC32.
    #[must_use]
    pub fn new(
        stream_id: impl Into<String>,
        generation: u64,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
        state: CheckpointState,
    ) -> Self {
        let stream_id = stream_id.into();
        let crc32 = Self::compute_crc32(&stream_id, position, schema_version, &snapshot);
        Self {
            stream_id,
            generation,
            position,
            schema_version,
            snapshot,
            crc32,
            state,
        }
    }

    /// Verify that `crc32` matches `(stream_id, position, schema_version, snapshot)`.
    #[must_use]
    pub fn verify_integrity(&self) -> bool {
        Self::compute_crc32(
            &self.stream_id,
            self.position,
            self.schema_version,
            &self.snapshot,
        ) == self.crc32
    }

    /// Convert into a [`StreamCheckpoint`] for subscriber gap resynchronization.
    #[must_use]
    pub fn to_stream_checkpoint(&self) -> StreamCheckpoint {
        StreamCheckpoint {
            position: self.position,
            schema_version: self.schema_version,
            snapshot: self.snapshot.clone(),
        }
    }
}

/// How compaction treats active stream subscriptions and projection cursors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubscriberRetentionMode {
    /// Preserve all stream facts still needed by any active subscriber cursor (`acked_pos + 1`).
    BlockActive,
    /// Allow pruning past lagging subscribers only when a verified active checkpoint covers
    /// the pruned prefix so subscribers explicitly observe `SubscriptionPoll::Gap` with a
    /// compatible snapshot instead of silently skipping events.
    AllowResyncWithCheckpoint,
}

/// Explicit retention boundaries enforced during guarded stream compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetentionPolicy {
    /// Optional audit retention floor: facts at or above this position are never pruned.
    pub audit_retain_from: Option<u64>,
    /// Policy governing active stream subscriptions and projection cursors.
    pub subscriber_mode: SubscriberRetentionMode,
    /// Maximum number of stream rows deleted per prune transaction batch.
    pub prune_batch_size: usize,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            audit_retain_from: None,
            subscriber_mode: SubscriberRetentionMode::BlockActive,
            prune_batch_size: 500,
        }
    }
}

/// Computed effective prune boundary and retention attribution for safe compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PruneBoundaryPlan {
    /// Exclusive upper bound: facts with `position < effective_retain_from` may be pruned.
    pub effective_retain_from: u64,
    /// `true` if `policy.audit_retain_from` strictly lowered the prune boundary.
    pub retained_by_audit: bool,
    /// `true` if an active subscriber cursor strictly lowered the prune boundary.
    pub retained_by_subscribers: bool,
}

/// Compute the single-source-of-truth compaction prune boundary.
///
/// `min_active_subscriber_acked` is the minimum `acked_pos` across active stream
/// subscriptions on the stream (`None` when there are no active subscriptions).
#[must_use]
pub fn compute_prune_boundary(
    active_checkpoint_pos: u64,
    retain_from_pos: u64,
    policy: RetentionPolicy,
    min_active_subscriber_acked: Option<u64>,
) -> PruneBoundaryPlan {
    let checkpoint_cap = active_checkpoint_pos.saturating_add(1);
    let mut effective = retain_from_pos.min(checkpoint_cap);
    let mut retained_by_audit = false;
    let mut retained_by_subscribers = false;

    if let Some(audit_floor) = policy.audit_retain_from
        && audit_floor < effective
    {
        effective = audit_floor;
        retained_by_audit = true;
    }

    if policy.subscriber_mode == SubscriberRetentionMode::BlockActive
        && let Some(min_acked) = min_active_subscriber_acked
    {
        let sub_floor = min_acked.saturating_add(1);
        if sub_floor < effective {
            effective = sub_floor;
            retained_by_subscribers = true;
        }
    }

    PruneBoundaryPlan {
        effective_retain_from: effective,
        retained_by_audit,
        retained_by_subscribers,
    }
}

/// Validate that `staged` is eligible for promotion to `Active`.
///
/// Rejects non-`Staging` checkpoints, corrupt CRC32 checksums, positions beyond
/// `latest_pos`, and regressions below an existing active checkpoint position.
pub fn validate_checkpoint_promotion(
    staged: &VerifiedCheckpoint,
    active_position: Option<u64>,
    latest_pos: u64,
) -> Result<(), DurableError> {
    if staged.state != CheckpointState::Staging {
        return Err(DurableError::CheckpointInvalid(format!(
            "checkpoint generation {} is {:?}, expected Staging",
            staged.generation, staged.state
        )));
    }
    if !staged.verify_integrity() {
        return Err(DurableError::CheckpointInvalid(String::from(
            "staging checkpoint CRC32 verification failed",
        )));
    }
    if staged.position > latest_pos {
        return Err(DurableError::CheckpointInvalid(format!(
            "checkpoint position {} exceeds stream latest {latest_pos}",
            staged.position
        )));
    }
    if let Some(active_pos) = active_position
        && active_pos > staged.position
    {
        return Err(DurableError::CheckpointInvalid(format!(
            "checkpoint position {} regresses below active checkpoint position {active_pos}",
            staged.position
        )));
    }
    Ok(())
}

/// Atomic consistent snapshot of checkpoints and stream history for replay.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplaySnapshot {
    /// All persisted checkpoint generations for the stream.
    pub checkpoints: Vec<VerifiedCheckpoint>,
    /// Earliest retained stream position (`0` if empty).
    pub earliest_pos: u64,
    /// Latest committed stream position (`0` if empty).
    pub latest_pos: u64,
    /// Retained stream events in ascending position order.
    pub events: Vec<StreamEvent>,
}

/// Result of guarded two-phase compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionReport {
    /// Generation of the verified active checkpoint anchoring compaction.
    pub checkpoint_generation: u64,
    /// Stream position covered by the verified active checkpoint.
    pub checkpoint_position: u64,
    /// Number of superseded facts removed from the stream.
    pub pruned_events: usize,
    /// Resulting earliest available position in the stream.
    pub earliest_pos: u64,
    /// `true` if `audit_retain_from` capped the prune boundary.
    pub retained_by_audit: bool,
    /// `true` if an active subscriber/projection cursor capped the prune boundary.
    pub retained_by_subscribers: bool,
}

/// Errors produced by event-sourced replay and codec decoding.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum EventSourcingError {
    /// Encountered a fact recorded under an unknown future schema version.
    #[error("unknown fact schema version {0}")]
    UnknownFactSchema(u32),
    /// Encountered a checkpoint snapshot recorded under an unknown future schema version.
    #[error("unknown snapshot schema version {0}")]
    UnknownSnapshotSchema(u32),
    /// Fact or snapshot payload bytes failed deserialization or schema migration.
    #[error("event sourcing decode failure: {0}")]
    Decode(String),
    /// Detected a missing position in the required replay suffix.
    #[error("event stream gap: expected position {expected}, found {found:?}")]
    HistoryGap {
        /// Next contiguous stream position required for replay.
        expected: u64,
        /// Actual next position observed in storage, if any.
        found: Option<u64>,
    },
    /// Active checkpoint was corrupted and no trusted prior checkpoint + complete suffix exists.
    #[error("corrupt checkpoint at position {position} with no trusted fallback: {reason}")]
    CorruptCheckpointWithoutFallback {
        /// Stream position of the damaged checkpoint.
        position: u64,
        /// Safe diagnostic detail.
        reason: String,
    },
    /// Underlying durable host failure.
    #[error("durable host error: {0}")]
    Host(#[from] DurableError),
}

/// Versioned codec for domain facts replayed via [`Aggregate::evolve`].
pub trait FactCodec<E>: Send + Sync {
    /// Schema version written for newly committed facts.
    const CURRENT_VERSION: u32;

    /// Encode a domain fact at [`Self::CURRENT_VERSION`].
    fn encode(&self, event: &E) -> Result<Vec<u8>, EventSourcingError>;

    /// Decode or migrate a stored fact recorded under `version`.
    fn decode_version(&self, version: u32, raw: &[u8]) -> Result<E, EventSourcingError>;
}

/// Versioned codec for aggregate checkpoint snapshots.
pub trait SnapshotCodec<A>: Send + Sync {
    /// Schema version written for newly installed checkpoints.
    const CURRENT_VERSION: u32;

    /// Encode aggregate state at [`Self::CURRENT_VERSION`].
    fn encode(&self, state: &A) -> Result<Vec<u8>, EventSourcingError>;

    /// Decode or migrate a stored snapshot recorded under `version`.
    fn decode_version(&self, version: u32, raw: &[u8]) -> Result<A, EventSourcingError>;
}

/// Outcome of pure `evolve`-only aggregate reconstruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayResult<A> {
    /// Reconstructed aggregate state at `stream_revision`.
    pub state: A,
    /// Final stream revision covered by `state`.
    pub stream_revision: u64,
    /// Checkpoint position used as the starting base (`None` if replayed from genesis).
    pub used_checkpoint_pos: Option<u64>,
    /// Number of domain facts applied via [`Aggregate::evolve`].
    pub replayed_events: usize,
    /// `true` if a corrupted newer checkpoint was skipped in favor of a trusted prior base.
    pub fell_back_from_corrupt_checkpoint: bool,
}

/// Pure `evolve`-only replay from verified checkpoints and stream facts.
///
/// Guarantees:
/// - Never invokes [`Aggregate::decide`], timers, outbox writers, or external I/O.
/// - Fails closed on unknown fact or snapshot schemas (`UnknownFactSchema` / `UnknownSnapshotSchema`).
/// - Detects any non-contiguous gap in the suffix (`HistoryGap`).
/// - Falls back past a corrupted checkpoint ONLY when a trusted prior checkpoint (or full
///   unpruned genesis history starting at position 1) plus a complete contiguous suffix exists.
pub fn replay_aggregate<A, FC, SC>(
    initial: A,
    checkpoints: &[VerifiedCheckpoint],
    events: &[StreamEvent],
    earliest_pos: u64,
    latest_pos: u64,
    fact_codec: &FC,
    snapshot_codec: &SC,
) -> Result<ReplayResult<A>, EventSourcingError>
where
    A: Aggregate + Clone,
    FC: FactCodec<A::Event>,
    SC: SnapshotCodec<A>,
{
    if latest_pos == 0 {
        return Ok(ReplayResult {
            state: initial,
            stream_revision: 0,
            used_checkpoint_pos: None,
            replayed_events: 0,
            fell_back_from_corrupt_checkpoint: false,
        });
    }

    let mut trusted: Vec<&VerifiedCheckpoint> = checkpoints
        .iter()
        .filter(|cp| {
            matches!(
                cp.state,
                CheckpointState::Active | CheckpointState::Superseded
            )
        })
        .collect();
    trusted.sort_by(|a, b| {
        b.position
            .cmp(&a.position)
            .then_with(|| b.generation.cmp(&a.generation))
    });

    let mut corrupt_seen: Option<(u64, String)> = None;

    for cp in trusted {
        match try_replay_from_checkpoint(
            cp,
            events,
            earliest_pos,
            latest_pos,
            fact_codec,
            snapshot_codec,
            corrupt_seen.is_some(),
        )? {
            CheckpointReplayStep::Done(result) => return Ok(result),
            CheckpointReplayStep::Corrupt(reason) => {
                corrupt_seen.get_or_insert((cp.position, reason));
            }
            CheckpointReplayStep::TryEarlier => {}
        }
    }

    // Fallback to genesis replay ONLY when full unpruned history from position 1 exists.
    // Any HistoryGap here is a real missing event in the unpruned suffix [earliest_pos, latest_pos],
    // so preserve it rather than masking it as CorruptCheckpointWithoutFallback.
    if earliest_pos <= 1 {
        let (state, count) = apply_contiguous_suffix(initial, 0, latest_pos, events, fact_codec)?;
        return Ok(ReplayResult {
            state,
            stream_revision: latest_pos,
            used_checkpoint_pos: None,
            replayed_events: count,
            fell_back_from_corrupt_checkpoint: corrupt_seen.is_some(),
        });
    }

    if let Some((position, reason)) = corrupt_seen {
        return Err(EventSourcingError::CorruptCheckpointWithoutFallback { position, reason });
    }
    Err(EventSourcingError::HistoryGap {
        expected: 1,
        found: (earliest_pos > 0).then_some(earliest_pos),
    })
}

enum CheckpointReplayStep<A> {
    Done(ReplayResult<A>),
    Corrupt(String),
    TryEarlier,
}

fn try_replay_from_checkpoint<A, FC, SC>(
    cp: &VerifiedCheckpoint,
    events: &[StreamEvent],
    earliest_pos: u64,
    latest_pos: u64,
    fact_codec: &FC,
    snapshot_codec: &SC,
    corrupt_seen: bool,
) -> Result<CheckpointReplayStep<A>, EventSourcingError>
where
    A: Aggregate + Clone,
    FC: FactCodec<A::Event>,
    SC: SnapshotCodec<A>,
{
    if cp.position > latest_pos {
        return Ok(CheckpointReplayStep::Corrupt(format!(
            "checkpoint position {} exceeds stream latest {latest_pos}",
            cp.position
        )));
    }
    if !cp.verify_integrity() {
        return Ok(CheckpointReplayStep::Corrupt(String::from(
            "CRC32 mismatch",
        )));
    }
    let decoded = match snapshot_codec.decode_version(cp.schema_version, &cp.snapshot) {
        Ok(state) => state,
        Err(err @ EventSourcingError::UnknownSnapshotSchema(_)) => return Err(err),
        Err(EventSourcingError::Decode(reason)) => {
            return Ok(CheckpointReplayStep::Corrupt(reason));
        }
        Err(other) => return Err(other),
    };
    match apply_contiguous_suffix(decoded, cp.position, latest_pos, events, fact_codec) {
        Ok((state, count)) => Ok(CheckpointReplayStep::Done(ReplayResult {
            state,
            stream_revision: latest_pos,
            used_checkpoint_pos: Some(cp.position),
            replayed_events: count,
            fell_back_from_corrupt_checkpoint: corrupt_seen,
        })),
        // Only treat a gap as fallback-ineligible when prefix events `< earliest_pos` were pruned.
        // A gap at `expected >= earliest_pos` is a real hole in the unpruned suffix and must surface.
        Err(EventSourcingError::HistoryGap { expected, .. })
            if corrupt_seen && expected < earliest_pos =>
        {
            Ok(CheckpointReplayStep::TryEarlier)
        }
        Err(err) => Err(err),
    }
}

fn apply_contiguous_suffix<A, FC>(
    mut state: A,
    base_pos: u64,
    latest_pos: u64,
    events: &[StreamEvent],
    fact_codec: &FC,
) -> Result<(A, usize), EventSourcingError>
where
    A: Aggregate,
    FC: FactCodec<A::Event>,
{
    if base_pos >= latest_pos {
        return Ok((state, 0));
    }
    let mut expected = base_pos.saturating_add(1);
    let mut count = 0usize;
    for ev in events {
        if ev.position <= base_pos {
            continue;
        }
        if ev.position > latest_pos {
            break;
        }
        if ev.position != expected {
            return Err(EventSourcingError::HistoryGap {
                expected,
                found: Some(ev.position),
            });
        }
        let fact = fact_codec.decode_version(ev.schema_version, &ev.payload)?;
        state = state.evolve(&fact);
        expected = expected.saturating_add(1);
        count += 1;
        if ev.position == latest_pos {
            break;
        }
    }
    if expected <= latest_pos {
        return Err(EventSourcingError::HistoryGap {
            expected,
            found: None,
        });
    }
    Ok((state, count))
}

/// High-level async helper driving pure replay and verified two-phase compaction over
/// any [`DurableHost`] (`MemoryDurableHost`, `SqliteDurableHost`, `PostgresDurableHost`).
pub struct EventSourcedReplayEngine;

impl EventSourcedReplayEngine {
    /// Load checkpoints and stream history atomically from `host` and rebuild aggregate
    /// state strictly via [`Aggregate::evolve`].
    pub async fn replay<H, A, FC, SC>(
        host: &H,
        stream_id: &str,
        initial: A,
        fact_codec: &FC,
        snapshot_codec: &SC,
    ) -> Result<ReplayResult<A>, EventSourcingError>
    where
        H: DurableHost,
        A: Aggregate + Clone,
        FC: FactCodec<A::Event>,
        SC: SnapshotCodec<A>,
    {
        let snapshot = host.load_replay_snapshot(stream_id).await?;
        replay_aggregate(
            initial,
            &snapshot.checkpoints,
            &snapshot.events,
            snapshot.earliest_pos,
            snapshot.latest_pos,
            fact_codec,
            snapshot_codec,
        )
    }

    /// Perform full two-phase crash-safe compaction:
    /// 1. Install staging checkpoint with CRC32.
    /// 2. Verify readback CRC32, snapshot decodeability, and suffix continuity, then promote.
    /// 3. Prune facts older than `retain_from_pos` respecting [`RetentionPolicy`].
    ///
    /// Preserves structured [`EventSourcingError`] failures from `snapshot_codec`
    /// (such as [`EventSourcingError::UnknownSnapshotSchema`] or [`EventSourcingError::Decode`])
    /// rather than flattening them into string diagnostics.
    pub async fn compact_verified<H, A, SC>(
        host: &H,
        stream_id: &str,
        position: u64,
        state: &A,
        snapshot_codec: &SC,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> Result<CompactionReport, EventSourcingError>
    where
        H: DurableHost,
        A: Aggregate,
        SC: SnapshotCodec<A>,
    {
        let encoded = snapshot_codec.encode(state)?;
        let staged = host
            .install_staging_checkpoint(stream_id, position, SC::CURRENT_VERSION, encoded)
            .await?;
        let decode_error = Mutex::new(None);
        let promote_res = host
            .verify_and_promote_checkpoint(stream_id, staged.generation, |schema, bytes| {
                match snapshot_codec.decode_version(schema, bytes) {
                    Ok(_) => Ok(()),
                    Err(err) => {
                        let detail = err.to_string();
                        *decode_error.lock().unwrap_or_else(PoisonError::into_inner) = Some(err);
                        Err(detail)
                    }
                }
            })
            .await;
        if let Err(err) = promote_res {
            if let Some(structured) = decode_error
                .into_inner()
                .unwrap_or_else(PoisonError::into_inner)
            {
                return Err(structured);
            }
            return Err(EventSourcingError::Host(err));
        }
        let report = host
            .prune_stream_with_policy(stream_id, retain_from_pos, policy)
            .await?;
        Ok(report)
    }
}

/// Pure, duplicate-safe read-model projection sink folded from committed durable stream events
/// (`X03`).
pub trait ProjectionApplier<E> {
    /// Fold one committed fact at `(stream_id, position)`.
    ///
    /// Returns `true` if newly applied, or `false` if `(stream_id, position)` was a duplicate.
    fn apply_fact(&mut self, stream_id: &str, position: u64, event: &E) -> bool;
}

/// Summary of replaying a durable fact stream into a pure read-model projection (`X03`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectionReplayReport {
    /// Total stream events inspected.
    pub inspected: usize,
    /// Newly applied events.
    pub applied: usize,
    /// Duplicate events skipped idempotently.
    pub duplicates_skipped: usize,
    /// Highest stream position observed (`0` if stream was empty).
    pub last_position: u64,
}

/// Replay committed facts from `stream_id` starting after `after_position` through `codec`
/// into `projection` with zero mutations to the write-side aggregate or host.
///
/// # Errors
/// Returns [`EventSourcingError`] if reading the stream or decoding any fact fails.
pub async fn replay_fact_stream<H, E, C, P>(
    host: &H,
    stream_id: &str,
    after_position: u64,
    codec: &C,
    projection: &mut P,
) -> Result<ProjectionReplayReport, EventSourcingError>
where
    H: DurableHost,
    C: FactCodec<E>,
    P: ProjectionApplier<E>,
{
    let events = match host
        .read_stream_after(stream_id, after_position, usize::MAX)
        .await?
    {
        SubscriptionPoll::Events(events) => events,
        SubscriptionPoll::Gap { report, .. } => {
            return Err(EventSourcingError::HistoryGap {
                expected: report.expected_next,
                found: Some(report.earliest_available),
            });
        }
    };
    let mut report = ProjectionReplayReport::default();
    for ev in events {
        let decoded = codec.decode_version(ev.schema_version, &ev.payload)?;
        report.inspected += 1;
        report.last_position = report.last_position.max(ev.position);
        if projection.apply_fact(&ev.stream_id, ev.position, &decoded) {
            report.applied += 1;
        } else {
            report.duplicates_skipped += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    struct SumAgg(i64);

    impl Aggregate for SumAgg {
        type Command = i64;
        type Event = i64;
        type Rejection = &'static str;

        fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
            Ok(*command)
        }

        fn evolve(&self, event: &Self::Event) -> Self {
            Self(self.0 + event)
        }
    }

    struct SumCodec;

    impl FactCodec<i64> for SumCodec {
        const CURRENT_VERSION: u32 = 1;

        fn encode(&self, event: &i64) -> Result<Vec<u8>, EventSourcingError> {
            Ok(event.to_be_bytes().to_vec())
        }

        fn decode_version(&self, version: u32, raw: &[u8]) -> Result<i64, EventSourcingError> {
            match version {
                1 => {
                    let bytes: [u8; 8] = raw
                        .try_into()
                        .map_err(|_| EventSourcingError::Decode(String::from("bad i64 len")))?;
                    Ok(i64::from_be_bytes(bytes))
                }
                other => Err(EventSourcingError::UnknownFactSchema(other)),
            }
        }
    }

    impl SnapshotCodec<SumAgg> for SumCodec {
        const CURRENT_VERSION: u32 = 1;

        fn encode(&self, state: &SumAgg) -> Result<Vec<u8>, EventSourcingError> {
            Ok(state.0.to_be_bytes().to_vec())
        }

        fn decode_version(&self, version: u32, raw: &[u8]) -> Result<SumAgg, EventSourcingError> {
            match version {
                1 => {
                    let bytes: [u8; 8] = raw
                        .try_into()
                        .map_err(|_| EventSourcingError::Decode(String::from("bad snap len")))?;
                    Ok(SumAgg(i64::from_be_bytes(bytes)))
                }
                other => Err(EventSourcingError::UnknownSnapshotSchema(other)),
            }
        }
    }

    fn mk_event(pos: u64, delta: i64) -> StreamEvent {
        StreamEvent {
            stream_id: String::from("es:sum"),
            position: pos,
            address: String::from("sum"),
            turn_seq: pos,
            schema_version: 1,
            payload: delta.to_be_bytes().to_vec(),
        }
    }

    #[test]
    fn point_in_time_replay_at_base_pos_does_not_over_replay_later_events() {
        let events = vec![
            mk_event(1, 10),
            mk_event(2, 20),
            mk_event(3, 30),
            mk_event(4, 40),
            mk_event(5, 50),
        ];

        // Direct apply_contiguous_suffix with base_pos == latest_pos and trailing events > latest_pos.
        let (state, count) =
            apply_contiguous_suffix(SumAgg(60), 3, 3, &events, &SumCodec).expect("exact base");
        assert_eq!(state, SumAgg(60));
        assert_eq!(count, 0);

        // replay_aggregate with checkpoint at latest_pos = 3 while events contains 4..=5.
        let cp3 = VerifiedCheckpoint::new(
            "es:sum",
            1,
            3,
            1,
            60_i64.to_be_bytes().to_vec(),
            CheckpointState::Active,
        );
        let res = replay_aggregate(SumAgg(0), &[cp3], &events, 1, 3, &SumCodec, &SumCodec)
            .expect("point-in-time replay");
        assert_eq!(res.state, SumAgg(60));
        assert_eq!(res.stream_revision, 3);
        assert_eq!(res.used_checkpoint_pos, Some(3));
        assert_eq!(res.replayed_events, 0);

        // Missing event 3 with trailing events 4..=5 fails with HistoryGap(3, None) without decoding 4.
        let gapped = vec![mk_event(1, 10), mk_event(2, 20), mk_event(4, 40)];
        let gap = apply_contiguous_suffix(SumAgg(30), 2, 3, &gapped, &SumCodec)
            .expect_err("missing pos 3");
        assert_eq!(
            gap,
            EventSourcingError::HistoryGap {
                expected: 3,
                found: None,
            }
        );
    }

    #[test]
    fn replay_preserves_history_gap_in_unpruned_suffix_even_after_corrupt_checkpoint() {
        let mut corrupt_cp2 = VerifiedCheckpoint::new(
            "es:sum",
            2,
            4,
            1,
            100_i64.to_be_bytes().to_vec(),
            CheckpointState::Active,
        );
        corrupt_cp2.snapshot[0] ^= 0xFF;

        let valid_cp1 = VerifiedCheckpoint::new(
            "es:sum",
            1,
            2,
            1,
            30_i64.to_be_bytes().to_vec(),
            CheckpointState::Superseded,
        );

        // Real hole at pos 3 inside unpruned [1..=5]: must surface HistoryGap, NOT CorruptCheckpointWithoutFallback.
        let gapped_unpruned = vec![
            mk_event(1, 10),
            mk_event(2, 20),
            mk_event(4, 40),
            mk_event(5, 50),
        ];
        let err = replay_aggregate(
            SumAgg(0),
            &[valid_cp1.clone(), corrupt_cp2.clone()],
            &gapped_unpruned,
            1,
            5,
            &SumCodec,
            &SumCodec,
        )
        .expect_err("must preserve real HistoryGap");
        assert_eq!(
            err,
            EventSourcingError::HistoryGap {
                expected: 3,
                found: Some(4),
            }
        );

        // Same hole with NO valid prior checkpoint (genesis fallback on unpruned stream): still HistoryGap.
        let err_genesis = replay_aggregate(
            SumAgg(0),
            &[corrupt_cp2.clone()],
            &gapped_unpruned,
            1,
            5,
            &SumCodec,
            &SumCodec,
        )
        .expect_err("genesis must preserve HistoryGap");
        assert_eq!(
            err_genesis,
            EventSourcingError::HistoryGap {
                expected: 3,
                found: Some(4),
            }
        );

        // Pruned prefix [1..=3] (`earliest_pos = 4`): valid_cp1 at pos 2 cannot bridge pruned pos 3,
        // so replay reports CorruptCheckpointWithoutFallback for corrupt_cp2.
        let pruned_suffix = vec![mk_event(4, 40), mk_event(5, 50)];
        let err_pruned = replay_aggregate(
            SumAgg(0),
            &[valid_cp1, corrupt_cp2],
            &pruned_suffix,
            4,
            5,
            &SumCodec,
            &SumCodec,
        )
        .expect_err("pruned prefix prevents fallback");
        assert!(matches!(
            err_pruned,
            EventSourcingError::CorruptCheckpointWithoutFallback { position: 4, .. }
        ));
    }

    #[test]
    fn compute_prune_boundary_and_promotion_validation() {
        let block_policy = RetentionPolicy {
            audit_retain_from: Some(20),
            subscriber_mode: SubscriberRetentionMode::BlockActive,
            prune_batch_size: 10,
        };
        let plan = compute_prune_boundary(25, 30, block_policy, Some(10));
        assert_eq!(
            plan,
            PruneBoundaryPlan {
                effective_retain_from: 11,
                retained_by_audit: true,
                retained_by_subscribers: true,
            }
        );

        let allow_policy = RetentionPolicy {
            audit_retain_from: Some(20),
            subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
            prune_batch_size: 10,
        };
        let plan_allow = compute_prune_boundary(25, 30, allow_policy, Some(10));
        assert_eq!(
            plan_allow,
            PruneBoundaryPlan {
                effective_retain_from: 20,
                retained_by_audit: true,
                retained_by_subscribers: false,
            }
        );

        let active_cp = VerifiedCheckpoint::new(
            "es:sum",
            1,
            25,
            1,
            250_i64.to_be_bytes().to_vec(),
            CheckpointState::Active,
        );
        assert!(matches!(
            validate_checkpoint_promotion(&active_cp, None, 30),
            Err(DurableError::CheckpointInvalid(_))
        ));

        let regressed = VerifiedCheckpoint::new(
            "es:sum",
            2,
            20,
            1,
            200_i64.to_be_bytes().to_vec(),
            CheckpointState::Staging,
        );
        assert!(matches!(
            validate_checkpoint_promotion(&regressed, Some(25), 30),
            Err(DurableError::CheckpointInvalid(_))
        ));
    }
}
