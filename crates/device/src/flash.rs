//! Bounded two-slot checksummed flash recovery (`RLFL`).
//!
//! Alternates generations between two fixed-capacity slots (`A` and `B`), writing a
//! complete CRC32-checksummed image to the inactive slot and verifying it by read-back
//! before advancing the active slot. A power cut during a write leaves the prior valid
//! generation intact; double corruption and newer incompatible schemas fail closed
//! rather than silently resetting a provisioned device counter.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::error::Error as CoreError;
use core::fmt;
use core::mem;
use core::str;

use relega_core::cbor::WireOperation;
use relega_core::domain::Address;
use relega_core::messaging::{AdmissionLevel, ProducerCounter};

/// 4-byte ASCII magic identifying a Relega flash slot image.
pub const FLASH_MAGIC: [u8; 4] = *b"RLFL";

/// Binary envelope format version for flash slot headers.
pub const FLASH_FORMAT_VERSION: u16 = 1;

const SLOT_HEADER_LEN: usize = 24;

/// Which of the two alternating flash slots holds a generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FlashSlot {
    /// Primary slot A.
    A,
    /// Secondary slot B.
    B,
}

impl FlashSlot {
    /// Return the opposite (inactive) slot.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
}

/// Low-level I/O error reported by a [`FlashBackend`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlashIoError {
    /// Target partition is out of space or rejected the write.
    PartitionFull,
    /// Hardware read or write failed before completing.
    IoFailure,
}

impl fmt::Display for FlashIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PartitionFull => f.write_str("flash partition full"),
            Self::IoFailure => f.write_str("flash backend I/O failure"),
        }
    }
}

impl CoreError for FlashIoError {}

/// Board or testbed flash driver abstraction (two bounded slots).
pub trait FlashBackend {
    /// Maximum byte size permitted per slot.
    fn slot_capacity(&self) -> usize;

    /// Read the raw bytes currently stored in `slot`.
    fn read_slot(&self, slot: FlashSlot) -> Result<Vec<u8>, FlashIoError>;

    /// Erase, program, and durably commit `data` into `slot`.
    fn write_slot(&mut self, slot: FlashSlot, data: &[u8]) -> Result<(), FlashIoError>;
}

/// Outcome recorded for the latest locally decided command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastCommandOutcome {
    /// Command was committed into aggregate state.
    Committed,
    /// Command was rejected with a domain refusal.
    Rejected,
}

/// Persisted metadata for the most recent command handled on the device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastCommandRecord {
    /// Producer-scoped monotonic message ID.
    pub message_id: u64,
    /// Immutable payload bytes for conflict detection.
    pub payload_bytes: Vec<u8>,
    /// Recorded outcome (`Committed` or `Rejected`).
    pub outcome: LastCommandOutcome,
}

/// One pending outbound command or fact retained until matching application ack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingOutput {
    /// Stable application message ID preserved across MQTT packet IDs and reboots.
    pub message_id: u64,
    /// Operation intent (`Tell`, `Publish`, etc.).
    pub operation: WireOperation,
    /// Logical payload type name.
    pub payload_type: String,
    /// Payload schema version.
    pub schema_version: u16,
    /// Immutable serialized payload bytes.
    pub payload: Vec<u8>,
}

/// Complete bounded state snapshot stored inside one flash generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlashRecord {
    /// Application schema version of `state_bytes`.
    pub schema_version: u16,
    /// Target entity address owned or targeted by this device.
    pub address: Address<i64>,
    /// Authenticated device producer identifier.
    pub producer_id: String,
    /// Next producer message ID (`None` means counter exhausted; never recycles).
    pub next_message_id: Option<u64>,
    /// Serialized aggregate state bytes.
    pub state_bytes: Vec<u8>,
    /// Latest local command receipt, if any.
    pub last_command: Option<LastCommandRecord>,
    /// Outstanding unacknowledged command or fact, if any.
    pub pending_output: Option<PendingOutput>,
}

impl FlashRecord {
    /// Restore a [`ProducerCounter`] from the persisted high-water mark.
    pub const fn counter(&self) -> ProducerCounter {
        ProducerCounter::from_next(self.next_message_id)
    }
}

/// Errors returned by [`FlashStore`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlashError {
    /// Underlying flash driver I/O or full-partition error.
    Backend(FlashIoError),
    /// Encoded generation exceeded the configured slot byte capacity.
    RecordTooLarge {
        /// Encoded record bytes.
        bytes: usize,
        /// Slot byte cap.
        capacity: usize,
    },
    /// Write budget / wear limit was exhausted.
    WriteBudgetExceeded {
        /// Configured maximum writes.
        limit: u32,
    },
    /// Slot holds a valid checksummed image from a newer incompatible format or schema.
    UnsupportedSchema {
        /// Found format version.
        format_version: u16,
        /// Found application schema version.
        schema_version: u16,
    },
    /// Both slots are damaged with no valid intact generation to recover.
    UnrecoverableCorruption,
    /// Verification read-back after writing the inactive slot failed.
    WriteVerificationFailed,
    /// Attempted to retire a pending output with a non-matching message ID.
    MismatchedAckId {
        /// Expected pending message ID (`None` if no output is pending).
        expected: Option<u64>,
        /// Received acknowledgment ID.
        got: u64,
    },
    /// No record has been initialized yet.
    Uninitialized,
    /// Pending output slot is already occupied (backpressure: retire first).
    PendingOutputFull {
        /// Currently unacknowledged message ID.
        pending_message_id: u64,
    },
}

impl fmt::Display for FlashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backend(err) => write!(f, "flash backend error: {err}"),
            Self::RecordTooLarge { bytes, capacity } => {
                write!(f, "flash record {bytes} bytes exceeds slot cap {capacity}")
            }
            Self::WriteBudgetExceeded { limit } => {
                write!(f, "flash write budget exceeded ({limit} writes)")
            }
            Self::UnsupportedSchema {
                format_version,
                schema_version,
            } => write!(
                f,
                "unsupported flash schema (format={format_version}, schema={schema_version})"
            ),
            Self::UnrecoverableCorruption => {
                f.write_str("both flash slots are corrupted; refusing silent re-initialization")
            }
            Self::WriteVerificationFailed => {
                f.write_str("flash read-back CRC verification failed after write")
            }
            Self::MismatchedAckId { expected, got } => {
                write!(
                    f,
                    "ack message_id {got} does not match pending {expected:?}"
                )
            }
            Self::Uninitialized => f.write_str("flash store has no committed generation"),
            Self::PendingOutputFull { pending_message_id } => {
                write!(
                    f,
                    "flash pending output slot occupied by message {pending_message_id}"
                )
            }
        }
    }
}

impl CoreError for FlashError {}

impl From<FlashIoError> for FlashError {
    fn from(value: FlashIoError) -> Self {
        Self::Backend(value)
    }
}

/// Flash wear and size counters tracked since boot for device budgeting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlashStats {
    /// Total committed slot writes performed since boot.
    pub writes: u32,
    /// Peak single-generation encoded size in bytes.
    pub peak_bytes: usize,
    /// Last active generation number (`0` when virgin).
    pub generation: u64,
}

/// Two-slot alternating CRC32-checksummed flash store.
///
/// Commits always target the inactive slot with read-back CRC verification, enforce
/// slot capacity and optional write-budget limits, and recover the newest intact
/// generation across torn writes while failing closed on unsupported schemas or
/// double-slot corruption.
#[derive(Debug)]
pub struct FlashStore<B> {
    backend: B,
    max_schema_version: u16,
    max_writes: Option<u32>,
    active_slot: Option<FlashSlot>,
    generation: u64,
    current: Option<FlashRecord>,
    stats: FlashStats,
}

impl<B: FlashBackend> FlashStore<B> {
    /// Recover the newest complete checksummed generation from `backend`.
    ///
    /// Distinguishes virgin slots, torn writes (falling back to the intact sibling),
    /// unrecoverable double corruption, and newer incompatible schemas.
    pub fn recover(
        backend: B,
        max_schema_version: u16,
        max_writes: Option<u32>,
    ) -> Result<Self, FlashError> {
        let slot_a = decode_slot(&backend.read_slot(FlashSlot::A)?, max_schema_version);
        let slot_b = decode_slot(&backend.read_slot(FlashSlot::B)?, max_schema_version);

        match (slot_a, slot_b) {
            (
                SlotState::Unsupported {
                    format_version,
                    schema_version,
                },
                _,
            )
            | (
                _,
                SlotState::Unsupported {
                    format_version,
                    schema_version,
                },
            ) => Err(FlashError::UnsupportedSchema {
                format_version,
                schema_version,
            }),
            (SlotState::Empty, SlotState::Empty) => Ok(Self {
                backend,
                max_schema_version,
                max_writes,
                active_slot: None,
                generation: 0,
                current: None,
                stats: FlashStats::default(),
            }),
            (SlotState::Valid(gen_a, rec_a), SlotState::Valid(gen_b, rec_b)) => {
                let (active_slot, generation, record) = if gen_b > gen_a {
                    (FlashSlot::B, gen_b, *rec_b)
                } else {
                    (FlashSlot::A, gen_a, *rec_a)
                };
                Ok(Self {
                    backend,
                    max_schema_version,
                    max_writes,
                    active_slot: Some(active_slot),
                    generation,
                    current: Some(record),
                    stats: FlashStats {
                        writes: 0,
                        peak_bytes: 0,
                        generation,
                    },
                })
            }
            (SlotState::Valid(generation, record), SlotState::Empty | SlotState::Corrupt) => {
                Ok(Self {
                    backend,
                    max_schema_version,
                    max_writes,
                    active_slot: Some(FlashSlot::A),
                    generation,
                    current: Some(*record),
                    stats: FlashStats {
                        writes: 0,
                        peak_bytes: 0,
                        generation,
                    },
                })
            }
            (SlotState::Empty | SlotState::Corrupt, SlotState::Valid(generation, record)) => {
                Ok(Self {
                    backend,
                    max_schema_version,
                    max_writes,
                    active_slot: Some(FlashSlot::B),
                    generation,
                    current: Some(*record),
                    stats: FlashStats {
                        writes: 0,
                        peak_bytes: 0,
                        generation,
                    },
                })
            }
            (SlotState::Corrupt, SlotState::Corrupt | SlotState::Empty)
            | (SlotState::Empty, SlotState::Corrupt) => Err(FlashError::UnrecoverableCorruption),
        }
    }

    /// Borrow the latest recovered or committed record (`None` if virgin).
    pub const fn current(&self) -> Option<&FlashRecord> {
        self.current.as_ref()
    }

    /// Active slot holding the latest committed generation.
    pub const fn active_slot(&self) -> Option<FlashSlot> {
        self.active_slot
    }

    /// Current generation number (`0` if virgin).
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Return current flash wear and peak-size telemetry.
    pub const fn stats(&self) -> FlashStats {
        self.stats
    }

    /// Access the underlying backend (for hardware stats or test fault injection).
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    /// Mutably access the underlying backend (for test fault injection).
    pub const fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Consume the store and return the underlying backend (for power-cycle reboot simulation).
    pub fn into_backend(self) -> B {
        self.backend
    }

    /// Atomically persist `record` as `generation + 1` in the inactive slot and verify it.
    pub fn commit(&mut self, record: FlashRecord) -> Result<u64, FlashError> {
        if record.schema_version > self.max_schema_version {
            return Err(FlashError::UnsupportedSchema {
                format_version: FLASH_FORMAT_VERSION,
                schema_version: record.schema_version,
            });
        }
        if let Some(limit) = self.max_writes
            && self.stats.writes >= limit
        {
            return Err(FlashError::WriteBudgetExceeded { limit });
        }

        let next_gen = self.generation.saturating_add(1);
        let encoded = encode_slot(next_gen, &record);
        let cap = self.backend.slot_capacity();
        if encoded.len() > cap {
            return Err(FlashError::RecordTooLarge {
                bytes: encoded.len(),
                capacity: cap,
            });
        }

        let target_slot = self.active_slot.map_or(FlashSlot::A, FlashSlot::other);
        self.backend.write_slot(target_slot, &encoded)?;

        // Verify read-back CRC and generation before flipping active slot.
        let read_back = self.backend.read_slot(target_slot)?;
        match decode_slot(&read_back, self.max_schema_version) {
            SlotState::Valid(gen_read, _) if gen_read == next_gen => {}
            _ => return Err(FlashError::WriteVerificationFailed),
        }

        self.active_slot = Some(target_slot);
        self.generation = next_gen;
        self.stats.writes = self.stats.writes.saturating_add(1);
        self.stats.peak_bytes = self.stats.peak_bytes.max(encoded.len());
        self.stats.generation = next_gen;
        self.current = Some(record);
        Ok(next_gen)
    }

    /// Retire the pending output only after receiving a matching application acknowledgment.
    pub fn retire_pending(&mut self, ack_message_id: u64) -> Result<u64, FlashError> {
        let current = self.current.as_ref().ok_or(FlashError::Uninitialized)?;
        let expected = current.pending_output.as_ref().map(|p| p.message_id);
        if expected != Some(ack_message_id) {
            return Err(FlashError::MismatchedAckId {
                expected,
                got: ack_message_id,
            });
        }
        let mut updated = current.clone();
        updated.pending_output = None;
        self.commit(updated)
    }
}

/// Fault injection modes for [`MemoryFlash`] power-cut and wear-limit testing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlashFault {
    /// Normal durable writes.
    #[default]
    None,
    /// Write only the first `keep_bytes` of the next slot write and fail (simulates power cut).
    TornWrite {
        /// Number of prefix bytes written before power loss.
        keep_bytes: usize,
    },
    /// Reject the next write with [`FlashIoError::PartitionFull`].
    PartitionFull,
}

/// In-memory two-slot flash simulator with torn-write and full-partition injection.
#[derive(Clone, Debug)]
pub struct MemoryFlash {
    capacity: usize,
    slot_a: Vec<u8>,
    slot_b: Vec<u8>,
    next_fault: FlashFault,
    /// Total slot erases simulated.
    pub erases: u32,
}

impl MemoryFlash {
    /// Create a virgin two-slot flash partition (all `0xFF`) with per-slot `capacity` bytes.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            slot_a: vec![0xFF; capacity],
            slot_b: vec![0xFF; capacity],
            next_fault: FlashFault::None,
            erases: 0,
        }
    }

    /// Arm a one-shot fault triggered on the next [`FlashBackend::write_slot`] call.
    pub const fn arm_fault(&mut self, fault: FlashFault) {
        self.next_fault = fault;
    }

    /// Corrupt a raw slot directly for adversarial recovery tests.
    pub fn write_raw_slot(&mut self, slot: FlashSlot, raw: Vec<u8>) {
        match slot {
            FlashSlot::A => self.slot_a = raw,
            FlashSlot::B => self.slot_b = raw,
        }
    }
}

impl FlashBackend for MemoryFlash {
    fn slot_capacity(&self) -> usize {
        self.capacity
    }

    fn read_slot(&self, slot: FlashSlot) -> Result<Vec<u8>, FlashIoError> {
        Ok(match slot {
            FlashSlot::A => self.slot_a.clone(),
            FlashSlot::B => self.slot_b.clone(),
        })
    }

    fn write_slot(&mut self, slot: FlashSlot, data: &[u8]) -> Result<(), FlashIoError> {
        if data.len() > self.capacity {
            return Err(FlashIoError::PartitionFull);
        }
        let fault = mem::take(&mut self.next_fault);
        match fault {
            FlashFault::None => {
                self.erases = self.erases.saturating_add(1);
                let target = match slot {
                    FlashSlot::A => &mut self.slot_a,
                    FlashSlot::B => &mut self.slot_b,
                };
                target.clear();
                target.extend_from_slice(data);
                Ok(())
            }
            FlashFault::TornWrite { keep_bytes } => {
                self.erases = self.erases.saturating_add(1);
                let target = match slot {
                    FlashSlot::A => &mut self.slot_a,
                    FlashSlot::B => &mut self.slot_b,
                };
                target.clear();
                let n = keep_bytes.min(data.len());
                target.extend_from_slice(&data[..n]);
                Err(FlashIoError::IoFailure)
            }
            FlashFault::PartitionFull => Err(FlashIoError::PartitionFull),
        }
    }
}

enum SlotState {
    Empty,
    Corrupt,
    Unsupported {
        format_version: u16,
        schema_version: u16,
    },
    Valid(u64, Box<FlashRecord>),
}

fn encode_slot(generation: u64, record: &FlashRecord) -> Vec<u8> {
    let body = encode_record_body(record);
    let body_len = u32::try_from(body.len()).unwrap_or(u32::MAX);
    let mut header = [0u8; 20];
    header[0..4].copy_from_slice(&FLASH_MAGIC);
    header[4..6].copy_from_slice(&FLASH_FORMAT_VERSION.to_be_bytes());
    header[6..8].copy_from_slice(&record.schema_version.to_be_bytes());
    header[8..16].copy_from_slice(&generation.to_be_bytes());
    header[16..20].copy_from_slice(&body_len.to_be_bytes());

    let mut crc_input = Vec::with_capacity(header.len() + body.len());
    crc_input.extend_from_slice(&header);
    crc_input.extend_from_slice(&body);
    let checksum = crc32(&crc_input);

    let mut out = Vec::with_capacity(SLOT_HEADER_LEN + body.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&checksum.to_be_bytes());
    out.extend_from_slice(&body);
    out
}

fn decode_slot(raw: &[u8], max_schema_version: u16) -> SlotState {
    if raw.is_empty() || raw.iter().all(|&b| b == 0xFF) {
        return SlotState::Empty;
    }
    if raw.len() < SLOT_HEADER_LEN {
        return SlotState::Corrupt;
    }
    if raw[0..4] != FLASH_MAGIC {
        return SlotState::Corrupt;
    }
    let format_version = u16::from_be_bytes([raw[4], raw[5]]);
    let schema_version = u16::from_be_bytes([raw[6], raw[7]]);
    let generation = u64::from_be_bytes([
        raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15],
    ]);
    let body_len = u32::from_be_bytes([raw[16], raw[17], raw[18], raw[19]]) as usize;
    let stored_crc = u32::from_be_bytes([raw[20], raw[21], raw[22], raw[23]]);

    let Some(end) = SLOT_HEADER_LEN.checked_add(body_len) else {
        return SlotState::Corrupt;
    };
    if raw.len() < end || generation == 0 {
        return SlotState::Corrupt;
    }
    let body = &raw[SLOT_HEADER_LEN..end];
    let mut crc_input = Vec::with_capacity(20 + body.len());
    crc_input.extend_from_slice(&raw[0..20]);
    crc_input.extend_from_slice(body);
    if crc32(&crc_input) != stored_crc {
        return SlotState::Corrupt;
    }
    if format_version > FLASH_FORMAT_VERSION || schema_version > max_schema_version {
        return SlotState::Unsupported {
            format_version,
            schema_version,
        };
    }
    if format_version != FLASH_FORMAT_VERSION {
        return SlotState::Unsupported {
            format_version,
            schema_version,
        };
    }
    match decode_record_body(body, schema_version) {
        Some(record) => SlotState::Valid(generation, Box::new(record)),
        None => SlotState::Corrupt,
    }
}

fn push_bytes(out: &mut Vec<u8>, slice: &[u8]) {
    let len = u32::try_from(slice.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(slice);
}

fn encode_record_body(rec: &FlashRecord) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&rec.address.namespace.to_be_bytes());
    out.extend_from_slice(&rec.address.id.to_be_bytes());
    push_bytes(&mut out, rec.producer_id.as_bytes());
    match rec.next_message_id {
        Some(next) => {
            out.push(1);
            out.extend_from_slice(&next.to_be_bytes());
        }
        None => out.push(0),
    }
    push_bytes(&mut out, &rec.state_bytes);
    match &rec.last_command {
        Some(last) => {
            out.push(1);
            out.extend_from_slice(&last.message_id.to_be_bytes());
            out.push(match last.outcome {
                LastCommandOutcome::Committed => 1,
                LastCommandOutcome::Rejected => 2,
            });
            push_bytes(&mut out, &last.payload_bytes);
        }
        None => out.push(0),
    }
    match &rec.pending_output {
        Some(pending) => {
            out.push(1);
            out.extend_from_slice(&pending.message_id.to_be_bytes());
            encode_wire_op(&mut out, pending.operation);
            push_bytes(&mut out, pending.payload_type.as_bytes());
            out.extend_from_slice(&pending.schema_version.to_be_bytes());
            push_bytes(&mut out, &pending.payload);
        }
        None => out.push(0),
    }
    out
}

fn encode_wire_op(out: &mut Vec<u8>, op: WireOperation) {
    match op {
        WireOperation::Tell { admission } => {
            out.push(1);
            out.push(match admission {
                AdmissionLevel::Memory => 0,
                AdmissionLevel::LocalDisk => 1,
                AdmissionLevel::Quorum => 2,
            });
        }
        WireOperation::Ask => out.push(2),
        WireOperation::Publish => out.push(4),
        WireOperation::Subscribe => out.push(5),
        WireOperation::Signal => out.push(6),
        WireOperation::Schedule => out.push(7),
        WireOperation::Query {
            min_revision,
            allow_stale,
        } => {
            out.push(3);
            out.push(u8::from(allow_stale));
            match min_revision {
                Some(rev) => {
                    out.push(1);
                    out.extend_from_slice(&rev.to_be_bytes());
                }
                None => out.push(0),
            }
        }
    }
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        let b = self.take(4)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        let b = self.take(8)?;
        Some(u64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn i64(&mut self) -> Option<i64> {
        let b = self.take(8)?;
        Some(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn bytes(&mut self) -> Option<Vec<u8>> {
        let len = self.u32()? as usize;
        Some(self.take(len)?.to_vec())
    }

    fn string(&mut self) -> Option<String> {
        let raw = self.bytes()?;
        let s = str::from_utf8(&raw).ok()?;
        Some(String::from(s))
    }
}

fn decode_wire_op(cur: &mut Cursor<'_>) -> Option<WireOperation> {
    match cur.u8()? {
        1 => {
            let admission = match cur.u8()? {
                0 => AdmissionLevel::Memory,
                1 => AdmissionLevel::LocalDisk,
                2 => AdmissionLevel::Quorum,
                _ => return None,
            };
            Some(WireOperation::Tell { admission })
        }
        2 => Some(WireOperation::Ask),
        3 => {
            let allow_stale = match cur.u8()? {
                0 => false,
                1 => true,
                _ => return None,
            };
            let min_revision = match cur.u8()? {
                0 => None,
                1 => Some(cur.u64()?),
                _ => return None,
            };
            Some(WireOperation::Query {
                min_revision,
                allow_stale,
            })
        }
        4 => Some(WireOperation::Publish),
        5 => Some(WireOperation::Subscribe),
        6 => Some(WireOperation::Signal),
        7 => Some(WireOperation::Schedule),
        _ => None,
    }
}

fn decode_record_body(body: &[u8], schema_version: u16) -> Option<FlashRecord> {
    let mut cur = Cursor(body);
    let namespace = cur.u64()?;
    let id = cur.i64()?;
    let producer_id = cur.string()?;
    let next_message_id = match cur.u8()? {
        0 => None,
        1 => Some(cur.u64()?),
        _ => return None,
    };
    let state_bytes = cur.bytes()?;
    let last_command = match cur.u8()? {
        0 => None,
        1 => {
            let message_id = cur.u64()?;
            let outcome = match cur.u8()? {
                1 => LastCommandOutcome::Committed,
                2 => LastCommandOutcome::Rejected,
                _ => return None,
            };
            let payload_bytes = cur.bytes()?;
            Some(LastCommandRecord {
                message_id,
                payload_bytes,
                outcome,
            })
        }
        _ => return None,
    };
    let pending_output = match cur.u8()? {
        0 => None,
        1 => {
            let message_id = cur.u64()?;
            let operation = decode_wire_op(&mut cur)?;
            let payload_type = cur.string()?;
            let pending_schema = cur.u16()?;
            let payload = cur.bytes()?;
            Some(PendingOutput {
                message_id,
                operation,
                payload_type,
                schema_version: pending_schema,
                payload,
            })
        }
        _ => return None,
    };
    if !cur.0.is_empty() {
        return None;
    }
    Some(FlashRecord {
        schema_version,
        address: Address { namespace, id },
        producer_id,
        next_message_id,
        state_bytes,
        last_command,
        pending_output,
    })
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0_u32; 256];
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
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in bytes {
        crc = (crc >> 8) ^ CRC32_TABLE[((crc ^ u32::from(byte)) & 0xFF) as usize];
    }
    !crc
}
