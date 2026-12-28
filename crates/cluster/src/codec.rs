//! Zero-dependency `#![no_std]` versioned binary codec (v2) with CRC32 integrity
//! checks for [`Durable`] disk images, [`Message`] peer packets, [`Command`],
//! [`Outcome`], and [`PartitionSnapshot`].
//!
//! Length headers are validated against configured bounds BEFORE allocating
//! buffers so malformed or oversized frames never cause unbounded allocation.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::chat::{
    Chat, ChatKey, Command, Intent, Machine, Outcome, Owner, Receipt, ReceiptId, ReceiptScope,
    Rejection, Ticket,
};
use crate::protocol::{
    Ballot, Durable, Message, PartitionSnapshot, Probe, TimerId, VoterConfig, WalDelta,
};
use crate::{NodeId, Worker};

/// Magic prefix identifying a versioned [`Durable`] replica image on disk.
pub const IMAGE_MAGIC: [u8; 4] = *b"RLCI";
/// Current format version for [`Durable`] disk images (v2: Joint Consensus + snapshots).
pub const IMAGE_VERSION: u16 = 2;

/// Magic prefix identifying a versioned append-only replica WAL file (`shard_{s}_node_{n}.wal`).
pub const WAL_MAGIC: [u8; 4] = *b"RLWL";
/// Current format version for append-only replica WAL files.
pub const WAL_VERSION: u16 = 2;

/// Magic prefix identifying a versioned cluster protocol packet payload.
pub const PACKET_MAGIC: [u8; 4] = *b"RLCP";
/// Current format version for [`Message`] packet payloads (v2: `InstallSnapshot` + `ChatKey.scope`).
pub const PACKET_VERSION: u16 = 2;

/// Maximum number of commands inside a single [`Command::Batch`] group commit.
pub const MAX_BATCH_COMMANDS: usize = 1024;

/// Default hard upper bound for a single encoded payload or snapshot (4 MiB).
pub const DEFAULT_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Maximum number of log entries decoded in one disk image (safety cap).
const MAX_LOG_ENTRIES: usize = 1_000_000;

/// Maximum number of intents in a single `Finish` command.
const MAX_INTENTS_PER_TURN: usize = 4096;

/// Maximum number of voters in one group (safety cap).
const MAX_VOTERS: usize = 256;

/// Maximum number of chats or receipts decoded in one partition snapshot (safety cap).
const MAX_SNAPSHOT_ENTRIES: usize = 1_000_000;

/// Errors produced when decoding versioned cluster images or packets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecError {
    /// Input ended before the expected field completed.
    Truncated,
    /// Trailing unparsed bytes remained after decoding a self-delimited image.
    TrailingBytes,
    /// Magic bytes did not match expected Relega cluster header.
    InvalidMagic,
    /// Format version is unsupported by this binary.
    UnsupportedVersion(u16),
    /// CRC32 integrity check failed (corrupt or partially written disk image).
    ChecksumMismatch,
    /// Declared length exceeded `max_bytes` before allocation.
    Oversized,
    /// Enum discriminant or invariant was invalid.
    InvalidTag(u8),
    /// Voter group in disk image or snapshot was empty or contained duplicate nodes.
    InvalidMembership,
    /// String field did not contain valid UTF-8.
    InvalidUtf8,
}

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
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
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

/// Compute standard IEEE 802.3 CRC32 without external crates using slice-by-8 tables.
#[must_use]
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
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
    !crc
}

/// Encode a complete [`Durable`] voter image with magic, version, and trailing CRC32.
#[must_use]
pub fn encode_durable(state: &Durable) -> Vec<u8> {
    let estimated = 256_usize.saturating_add(state.log.len().saturating_mul(96));
    let mut out = Vec::with_capacity(estimated);
    out.extend_from_slice(&IMAGE_MAGIC);
    put_u16(&mut out, IMAGE_VERSION);
    put_u64(&mut out, state.node);
    put_u64(&mut out, state.base_slot);
    put_u64(&mut out, state.base_config_version);
    encode_voter_config(&mut out, &state.base_config);
    out.push(encode_scope(state.scope));
    put_u64(&mut out, state.capacity as u64);
    put_u32(&mut out, state.max_attempts);
    match &state.base_snapshot {
        None => out.push(0),
        Some(machine) => {
            out.push(1);
            encode_machine(&mut out, machine);
        }
    }
    put_u64(&mut out, state.counter);
    encode_opt_ballot(&mut out, state.promised);
    match &state.accepted {
        None => out.push(0),
        Some((ballot, cmd)) => {
            out.push(1);
            encode_ballot(&mut out, *ballot);
            encode_command_into(&mut out, cmd);
        }
    }
    put_u32(&mut out, u32::try_from(state.log.len()).unwrap_or(u32::MAX));
    for cmd in &state.log {
        encode_command_into(&mut out, cmd);
    }
    let checksum = crc32(&out);
    put_u32(&mut out, checksum);
    out
}

/// Decode and validate a versioned [`Durable`] voter image.
pub fn decode_durable(bytes: &[u8], max_bytes: usize) -> Result<Durable, CodecError> {
    if bytes.len() > max_bytes {
        return Err(CodecError::Oversized);
    }
    if bytes.len() < 10 {
        return Err(CodecError::Truncated);
    }
    let (body, crc_slice) = bytes.split_at(bytes.len() - 4);
    let expected_crc = u32::from_be_bytes([crc_slice[0], crc_slice[1], crc_slice[2], crc_slice[3]]);
    if crc32(body) != expected_crc {
        return Err(CodecError::ChecksumMismatch);
    }
    let mut rd = Reader::new(body, max_bytes);
    if rd.take_fixed::<4>()? != IMAGE_MAGIC {
        return Err(CodecError::InvalidMagic);
    }
    let version = rd.get_u16()?;
    if version != IMAGE_VERSION {
        return Err(CodecError::UnsupportedVersion(version));
    }
    let node = rd.get_u64()?;
    let base_slot = rd.get_u64()?;
    let base_config_version = rd.get_u64()?;
    if base_config_version == 0 {
        return Err(CodecError::InvalidMembership);
    }
    let base_config = decode_voter_config(&mut rd)?;
    let scope = decode_scope(rd.get_u8()?)?;
    let capacity = usize::try_from(rd.get_u64()?).map_err(|_| CodecError::Oversized)?;
    let max_attempts = rd.get_u32()?;
    let base_snapshot = match rd.get_u8()? {
        0 => None,
        1 => {
            let machine = decode_machine(&mut rd)?;
            if machine.capacity() != capacity
                || machine.max_attempts() != max_attempts
                || machine.scope() != scope
                || machine.config() != &base_config
                || machine.config_version() != base_config_version
            {
                return Err(CodecError::InvalidMembership);
            }
            Some(Box::new(machine))
        }
        other => return Err(CodecError::InvalidTag(other)),
    };
    if (base_slot > 0) != base_snapshot.is_some() {
        return Err(CodecError::InvalidMembership);
    }
    let counter = rd.get_u64()?;
    let promised = decode_opt_ballot(&mut rd)?;
    let accepted = match rd.get_u8()? {
        0 => None,
        1 => {
            let ballot = decode_ballot(&mut rd)?;
            let cmd = decode_command_from(&mut rd)?;
            Some((ballot, cmd))
        }
        other => return Err(CodecError::InvalidTag(other)),
    };
    let log_len = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
    if log_len > MAX_LOG_ENTRIES {
        return Err(CodecError::Oversized);
    }
    let mut log = Vec::with_capacity(log_len.min(256));
    for _ in 0..log_len {
        log.push(decode_command_from(&mut rd)?);
    }
    if !rd.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    Ok(Durable {
        node,
        base_slot,
        base_config_version,
        base_config,
        base_snapshot,
        scope,
        capacity,
        max_attempts,
        log,
        counter,
        promised,
        accepted,
    })
}

/// Encode a protocol [`Message`] with version header.
#[must_use]
pub fn encode_message(message: &Message) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&PACKET_MAGIC);
    put_u16(&mut out, PACKET_VERSION);
    match message {
        Message::Probe(probe) => {
            out.push(1);
            encode_probe(&mut out, *probe);
        }
        Message::Prepare { slot, ballot } => {
            out.push(2);
            put_u64(&mut out, *slot);
            encode_ballot(&mut out, *ballot);
        }
        Message::Promise {
            slot,
            ballot,
            accepted,
        } => {
            out.push(3);
            put_u64(&mut out, *slot);
            encode_ballot(&mut out, *ballot);
            match accepted {
                None => out.push(0),
                Some((b, cmd)) => {
                    out.push(1);
                    encode_ballot(&mut out, *b);
                    encode_command_into(&mut out, cmd);
                }
            }
        }
        Message::Accept {
            slot,
            ballot,
            command,
        } => {
            out.push(4);
            put_u64(&mut out, *slot);
            encode_ballot(&mut out, *ballot);
            encode_command_into(&mut out, command);
        }
        Message::Accepted { slot, ballot } => {
            out.push(5);
            put_u64(&mut out, *slot);
            encode_ballot(&mut out, *ballot);
        }
        Message::Reject {
            slot,
            ballot,
            promised,
        } => {
            out.push(6);
            put_u64(&mut out, *slot);
            encode_ballot(&mut out, *ballot);
            encode_ballot(&mut out, *promised);
        }
        Message::Learn { slot, command } => {
            out.push(7);
            put_u64(&mut out, *slot);
            encode_command_into(&mut out, command);
        }
        Message::Sync { slot } => {
            out.push(8);
            put_u64(&mut out, *slot);
        }
        Message::InstallSnapshot(snapshot) => {
            out.push(9);
            put_u64(&mut out, snapshot.base_slot);
            put_u64(&mut out, snapshot.config_version);
            encode_voter_config(&mut out, &snapshot.config);
            encode_machine(&mut out, &snapshot.machine);
        }
    }
    out
}

/// Decode a versioned protocol [`Message`].
pub fn decode_message(bytes: &[u8], max_bytes: usize) -> Result<Message, CodecError> {
    if bytes.len() > max_bytes {
        return Err(CodecError::Oversized);
    }
    let mut rd = Reader::new(bytes, max_bytes);
    if rd.take_fixed::<4>()? != PACKET_MAGIC {
        return Err(CodecError::InvalidMagic);
    }
    let version = rd.get_u16()?;
    if version != PACKET_VERSION {
        return Err(CodecError::UnsupportedVersion(version));
    }
    let msg = match rd.get_u8()? {
        1 => Message::Probe(decode_probe(&mut rd)?),
        2 => Message::Prepare {
            slot: rd.get_u64()?,
            ballot: decode_ballot(&mut rd)?,
        },
        3 => {
            let slot = rd.get_u64()?;
            let ballot = decode_ballot(&mut rd)?;
            let accepted = match rd.get_u8()? {
                0 => None,
                1 => Some((decode_ballot(&mut rd)?, decode_command_from(&mut rd)?)),
                other => return Err(CodecError::InvalidTag(other)),
            };
            Message::Promise {
                slot,
                ballot,
                accepted,
            }
        }
        4 => Message::Accept {
            slot: rd.get_u64()?,
            ballot: decode_ballot(&mut rd)?,
            command: decode_command_from(&mut rd)?,
        },
        5 => Message::Accepted {
            slot: rd.get_u64()?,
            ballot: decode_ballot(&mut rd)?,
        },
        6 => Message::Reject {
            slot: rd.get_u64()?,
            ballot: decode_ballot(&mut rd)?,
            promised: decode_ballot(&mut rd)?,
        },
        7 => Message::Learn {
            slot: rd.get_u64()?,
            command: decode_command_from(&mut rd)?,
        },
        8 => Message::Sync {
            slot: rd.get_u64()?,
        },
        9 => {
            let base_slot = rd.get_u64()?;
            let config_version = rd.get_u64()?;
            if base_slot == 0 || config_version == 0 {
                return Err(CodecError::InvalidMembership);
            }
            let config = decode_voter_config(&mut rd)?;
            let machine = decode_machine(&mut rd)?;
            if machine.config() != &config || machine.config_version() != config_version {
                return Err(CodecError::InvalidMembership);
            }
            Message::InstallSnapshot(PartitionSnapshot {
                base_slot,
                config_version,
                config,
                machine,
            })
        }
        other => return Err(CodecError::InvalidTag(other)),
    };
    if !rd.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    Ok(msg)
}

/// Encode one incremental [`WalDelta`] into a length- and CRC32-framed WAL record:
/// `[len: u32 BE][body bytes][crc32(body): u32 BE]`.
#[must_use]
pub fn encode_wal_frame(delta: &WalDelta) -> Vec<u8> {
    let body = encode_wal_delta(delta);
    let mut frame = Vec::with_capacity(body.len() + 8);
    put_u32(&mut frame, u32::try_from(body.len()).unwrap_or(u32::MAX));
    frame.extend_from_slice(&body);
    let checksum = crc32(&body);
    put_u32(&mut frame, checksum);
    frame
}

/// Encode one [`WalDelta`] body (without outer length/CRC framing).
#[must_use]
pub fn encode_wal_delta(delta: &WalDelta) -> Vec<u8> {
    let mut out = Vec::with_capacity(96);
    match delta {
        WalDelta::ReserveBallot {
            slot,
            counter,
            promised,
        } => {
            out.push(1);
            put_u64(&mut out, *slot);
            put_u64(&mut out, *counter);
            encode_ballot(&mut out, *promised);
        }
        WalDelta::Vote {
            slot,
            promised,
            accepted,
        } => {
            out.push(2);
            put_u64(&mut out, *slot);
            encode_ballot(&mut out, *promised);
            match accepted {
                None => out.push(0),
                Some((ballot, cmd)) => {
                    out.push(1);
                    encode_ballot(&mut out, *ballot);
                    encode_command_into(&mut out, cmd);
                }
            }
        }
        WalDelta::Commit { slot, command } => {
            out.push(3);
            put_u64(&mut out, *slot);
            encode_command_into(&mut out, command);
        }
        WalDelta::ReplaceImage(durable) => {
            out.push(4);
            let encoded = encode_durable(durable);
            put_bytes(&mut out, &encoded);
        }
    }
    out
}

/// Decode one [`WalDelta`] body validated against `max_bytes`.
pub fn decode_wal_delta(bytes: &[u8], max_bytes: usize) -> Result<WalDelta, CodecError> {
    if bytes.len() > max_bytes {
        return Err(CodecError::Oversized);
    }
    let mut rd = Reader::new(bytes, max_bytes);
    let delta = match rd.get_u8()? {
        1 => WalDelta::ReserveBallot {
            slot: rd.get_u64()?,
            counter: rd.get_u64()?,
            promised: decode_ballot(&mut rd)?,
        },
        2 => {
            let slot = rd.get_u64()?;
            let promised = decode_ballot(&mut rd)?;
            let accepted = match rd.get_u8()? {
                0 => None,
                1 => Some((decode_ballot(&mut rd)?, decode_command_from(&mut rd)?)),
                other => return Err(CodecError::InvalidTag(other)),
            };
            WalDelta::Vote {
                slot,
                promised,
                accepted,
            }
        }
        3 => WalDelta::Commit {
            slot: rd.get_u64()?,
            command: decode_command_from(&mut rd)?,
        },
        4 => {
            let raw = rd.get_bytes()?;
            WalDelta::ReplaceImage(decode_durable(&raw, max_bytes)?)
        }
        other => return Err(CodecError::InvalidTag(other)),
    };
    if !rd.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    Ok(delta)
}

/// Decode the next length- and CRC32-framed WAL record from `bytes`, returning
/// `(delta, consumed_bytes)` on success.
pub fn decode_wal_frame(bytes: &[u8], max_bytes: usize) -> Result<(WalDelta, usize), CodecError> {
    if bytes.len() < 8 {
        return Err(CodecError::Truncated);
    }
    let len = usize::try_from(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .map_err(|_| CodecError::Oversized)?;
    if len == 0 || len > max_bytes {
        return Err(CodecError::Oversized);
    }
    let total = len.checked_add(8).ok_or(CodecError::Oversized)?;
    if bytes.len() < total {
        return Err(CodecError::Truncated);
    }
    let body = &bytes[4..4 + len];
    let crc_bytes = &bytes[4 + len..total];
    let expected = u32::from_be_bytes([crc_bytes[0], crc_bytes[1], crc_bytes[2], crc_bytes[3]]);
    if crc32(body) != expected {
        return Err(CodecError::ChecksumMismatch);
    }
    let delta = decode_wal_delta(body, max_bytes)?;
    Ok((delta, total))
}

/// Encode a single [`Command`].
#[must_use]
pub fn encode_command(cmd: &Command) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    encode_command_into(&mut out, cmd);
    out
}

/// Decode a single [`Command`].
pub fn decode_command(bytes: &[u8], max_bytes: usize) -> Result<Command, CodecError> {
    if bytes.len() > max_bytes {
        return Err(CodecError::Oversized);
    }
    let mut rd = Reader::new(bytes, max_bytes);
    let cmd = decode_command_from(&mut rd)?;
    if !rd.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    Ok(cmd)
}

/// Encode an [`Outcome`].
#[must_use]
pub fn encode_outcome(outcome: &Outcome) -> Vec<u8> {
    let mut out = Vec::with_capacity(48);
    encode_outcome_into(&mut out, outcome);
    out
}

fn encode_outcome_into(out: &mut Vec<u8>, outcome: &Outcome) {
    match outcome {
        Outcome::Barrier => out.push(1),
        Outcome::Admitted(seq) => {
            out.push(2);
            put_u64(out, *seq);
        }
        Outcome::Owned(owner) => {
            out.push(3);
            encode_owner(out, *owner);
        }
        Outcome::Begun(ticket) => {
            out.push(4);
            encode_ticket(out, ticket);
        }
        Outcome::Finished => out.push(5),
        Outcome::Acknowledged => out.push(6),
        Outcome::Draining => out.push(7),
        Outcome::Rejected(rej) => {
            out.push(8);
            out.push(match rej {
                Rejection::Full => 1,
                Rejection::ConflictingUpdate => 2,
                Rejection::Stale => 3,
                Rejection::Exhausted => 4,
            });
        }
        Outcome::Duplicate(seq) => {
            out.push(9);
            put_u64(out, *seq);
        }
        Outcome::Reconfigured { config_version } => {
            out.push(10);
            put_u64(out, *config_version);
        }
        Outcome::ReceiptsPruned(count) => {
            out.push(11);
            put_u64(out, *count);
        }
        Outcome::Batch(items) => {
            out.push(12);
            put_u32(out, u32::try_from(items.len()).unwrap_or(u32::MAX));
            for item in items {
                encode_outcome_into(out, item);
            }
        }
        Outcome::CommittedPruned(count) => {
            out.push(13);
            put_u64(out, *count);
        }
    }
}

/// Decode an [`Outcome`].
pub fn decode_outcome(bytes: &[u8]) -> Result<Outcome, CodecError> {
    let mut rd = Reader::new(bytes, DEFAULT_MAX_BYTES);
    let outcome = decode_outcome_from(&mut rd, true)?;
    if !rd.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    Ok(outcome)
}

fn decode_outcome_from(rd: &mut Reader<'_>, allow_batch: bool) -> Result<Outcome, CodecError> {
    match rd.get_u8()? {
        1 => Ok(Outcome::Barrier),
        2 => Ok(Outcome::Admitted(rd.get_u64()?)),
        3 => Ok(Outcome::Owned(decode_owner(rd)?)),
        4 => Ok(Outcome::Begun(decode_ticket(rd)?)),
        5 => Ok(Outcome::Finished),
        6 => Ok(Outcome::Acknowledged),
        7 => Ok(Outcome::Draining),
        8 => Ok(Outcome::Rejected(match rd.get_u8()? {
            1 => Rejection::Full,
            2 => Rejection::ConflictingUpdate,
            3 => Rejection::Stale,
            4 => Rejection::Exhausted,
            other => return Err(CodecError::InvalidTag(other)),
        })),
        9 => Ok(Outcome::Duplicate(rd.get_u64()?)),
        10 => Ok(Outcome::Reconfigured {
            config_version: rd.get_u64()?,
        }),
        11 => Ok(Outcome::ReceiptsPruned(rd.get_u64()?)),
        12 => {
            if !allow_batch {
                return Err(CodecError::InvalidTag(12));
            }
            let len = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
            if len > MAX_BATCH_COMMANDS {
                return Err(CodecError::Oversized);
            }
            let mut items = Vec::with_capacity(len.min(64));
            for _ in 0..len {
                items.push(decode_outcome_from(rd, false)?);
            }
            Ok(Outcome::Batch(items))
        }
        13 => Ok(Outcome::CommittedPruned(rd.get_u64()?)),
        other => Err(CodecError::InvalidTag(other)),
    }
}

const fn encode_scope(scope: ReceiptScope) -> u8 {
    match scope {
        ReceiptScope::Bot => 0,
        ReceiptScope::Entity => 1,
    }
}

const fn decode_scope(tag: u8) -> Result<ReceiptScope, CodecError> {
    match tag {
        0 => Ok(ReceiptScope::Bot),
        1 => Ok(ReceiptScope::Entity),
        other => Err(CodecError::InvalidTag(other)),
    }
}

fn encode_voter_list(out: &mut Vec<u8>, voters: &[NodeId]) {
    put_u32(out, u32::try_from(voters.len()).unwrap_or(u32::MAX));
    for &node in voters {
        put_u64(out, node);
    }
}

fn decode_voter_list(rd: &mut Reader<'_>) -> Result<Vec<NodeId>, CodecError> {
    let len = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
    if len == 0 || len > MAX_VOTERS {
        return Err(CodecError::InvalidMembership);
    }
    let mut out = Vec::with_capacity(len.min(32));
    for _ in 0..len {
        out.push(rd.get_u64()?);
    }
    if !VoterConfig::is_valid_group(&out) {
        return Err(CodecError::InvalidMembership);
    }
    Ok(out)
}

fn encode_voter_config(out: &mut Vec<u8>, cfg: &VoterConfig) {
    match cfg {
        VoterConfig::Single(voters) => {
            out.push(1);
            encode_voter_list(out, voters);
        }
        VoterConfig::Joint { old, new } => {
            out.push(2);
            encode_voter_list(out, old);
            encode_voter_list(out, new);
        }
    }
}

fn decode_voter_config(rd: &mut Reader<'_>) -> Result<VoterConfig, CodecError> {
    match rd.get_u8()? {
        1 => Ok(VoterConfig::Single(decode_voter_list(rd)?)),
        2 => Ok(VoterConfig::Joint {
            old: decode_voter_list(rd)?,
            new: decode_voter_list(rd)?,
        }),
        other => Err(CodecError::InvalidTag(other)),
    }
}

fn encode_machine(out: &mut Vec<u8>, machine: &Machine) {
    out.push(encode_scope(machine.scope()));
    put_u64(out, machine.capacity() as u64);
    put_u32(out, machine.max_attempts());
    put_u64(out, machine.config_version());
    encode_voter_config(out, machine.config());

    let chats = machine.chats_map();
    put_u32(out, u32::try_from(chats.len()).unwrap_or(u32::MAX));
    for (key, chat) in chats {
        encode_chat_key(out, key);
        encode_chat(out, chat);
    }

    let receipts = machine.receipts_map();
    put_u32(out, u32::try_from(receipts.len()).unwrap_or(u32::MAX));
    for ((bot, entity, update_id), receipt) in receipts {
        put_u64(out, *bot);
        match entity {
            None => out.push(0),
            Some((chat, scope)) => {
                out.push(1);
                put_i64(out, *chat);
                put_str(out, scope);
            }
        }
        put_i64(out, *update_id);
        encode_chat_key(out, &receipt.key);
        put_u64(out, receipt.seq);
        put_bytes(out, &receipt.payload);
    }
}

fn decode_machine(rd: &mut Reader<'_>) -> Result<Machine, CodecError> {
    let scope = decode_scope(rd.get_u8()?)?;
    let capacity = usize::try_from(rd.get_u64()?).map_err(|_| CodecError::Oversized)?;
    let max_attempts = rd.get_u32()?;
    let config_version = rd.get_u64()?;
    if config_version == 0 {
        return Err(CodecError::InvalidMembership);
    }
    let config = decode_voter_config(rd)?;

    let chat_count = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
    if chat_count > MAX_SNAPSHOT_ENTRIES {
        return Err(CodecError::Oversized);
    }
    let mut chats = BTreeMap::new();
    for _ in 0..chat_count {
        let key = decode_chat_key(rd)?;
        let chat = decode_chat(rd)?;
        chats.insert(key, chat);
    }

    let receipt_count = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
    if receipt_count > MAX_SNAPSHOT_ENTRIES {
        return Err(CodecError::Oversized);
    }
    let mut receipts: BTreeMap<ReceiptId, Receipt> = BTreeMap::new();
    for _ in 0..receipt_count {
        let bot = rd.get_u64()?;
        let entity = match rd.get_u8()? {
            0 => None,
            1 => Some((rd.get_i64()?, rd.get_str()?)),
            other => return Err(CodecError::InvalidTag(other)),
        };
        let update_id = rd.get_i64()?;
        let key = decode_chat_key(rd)?;
        let seq = rd.get_u64()?;
        let payload = rd.get_bytes()?;
        receipts.insert((bot, entity, update_id), Receipt { key, seq, payload });
    }

    Ok(Machine::from_snapshot_parts(
        capacity,
        max_attempts,
        scope,
        config_version,
        config,
        chats,
        receipts,
    ))
}

fn encode_chat(out: &mut Vec<u8>, chat: &Chat) {
    match chat.owner {
        None => out.push(0),
        Some(owner) => {
            out.push(1);
            encode_owner(out, owner);
        }
    }
    match chat.draining_to {
        None => out.push(0),
        Some(worker) => {
            out.push(1);
            encode_worker(out, worker);
        }
    }
    match &chat.running {
        None => out.push(0),
        Some(ticket) => {
            out.push(1);
            encode_ticket(out, ticket);
        }
    }
    put_u32(out, chat.attempts);
    match &chat.last_failure {
        None => out.push(0),
        Some(reason) => {
            out.push(1);
            put_bytes(out, reason);
        }
    }
    put_u64(out, chat.done);
    put_bytes(out, &chat.snapshot);
    put_u32(out, u32::try_from(chat.inbox.len()).unwrap_or(u32::MAX));
    for (update_id, payload) in &chat.inbox {
        put_i64(out, *update_id);
        put_bytes(out, payload);
    }
    put_u32(out, u32::try_from(chat.outbox.len()).unwrap_or(u32::MAX));
    for intent in &chat.outbox {
        put_u64(out, intent.seq);
        put_u64(out, intent.index as u64);
        put_bytes(out, &intent.payload);
    }
    put_u32(out, u32::try_from(chat.committed.len()).unwrap_or(u32::MAX));
    for (seq, list) in &chat.committed {
        put_u64(out, *seq);
        put_u32(out, u32::try_from(list.len()).unwrap_or(u32::MAX));
        for item in list {
            put_bytes(out, item);
        }
    }
}

fn decode_chat(rd: &mut Reader<'_>) -> Result<Chat, CodecError> {
    let owner = match rd.get_u8()? {
        0 => None,
        1 => Some(decode_owner(rd)?),
        other => return Err(CodecError::InvalidTag(other)),
    };
    let draining_to = match rd.get_u8()? {
        0 => None,
        1 => Some(decode_worker(rd)?),
        other => return Err(CodecError::InvalidTag(other)),
    };
    let running = match rd.get_u8()? {
        0 => None,
        1 => Some(decode_ticket(rd)?),
        other => return Err(CodecError::InvalidTag(other)),
    };
    let attempts = rd.get_u32()?;
    let last_failure = match rd.get_u8()? {
        0 => None,
        1 => Some(rd.get_bytes()?),
        other => return Err(CodecError::InvalidTag(other)),
    };
    let done = rd.get_u64()?;
    let snapshot = rd.get_bytes()?;

    let inbox_len = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
    if inbox_len > MAX_SNAPSHOT_ENTRIES {
        return Err(CodecError::Oversized);
    }
    let mut inbox = VecDeque::with_capacity(inbox_len.min(64));
    for _ in 0..inbox_len {
        inbox.push_back((rd.get_i64()?, rd.get_bytes()?));
    }

    let outbox_len = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
    if outbox_len > MAX_SNAPSHOT_ENTRIES {
        return Err(CodecError::Oversized);
    }
    let mut outbox = VecDeque::with_capacity(outbox_len.min(64));
    for _ in 0..outbox_len {
        outbox.push_back(Intent {
            seq: rd.get_u64()?,
            index: usize::try_from(rd.get_u64()?).map_err(|_| CodecError::Oversized)?,
            payload: rd.get_bytes()?,
        });
    }

    let committed_len = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
    if committed_len > MAX_SNAPSHOT_ENTRIES {
        return Err(CodecError::Oversized);
    }
    let mut committed = BTreeMap::new();
    for _ in 0..committed_len {
        let seq = rd.get_u64()?;
        let items_len = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
        if items_len > MAX_INTENTS_PER_TURN {
            return Err(CodecError::Oversized);
        }
        let mut items = Vec::with_capacity(items_len.min(32));
        for _ in 0..items_len {
            items.push(rd.get_bytes()?);
        }
        committed.insert(seq, items);
    }

    Ok(Chat {
        owner,
        draining_to,
        running,
        attempts,
        last_failure,
        done,
        snapshot,
        inbox,
        outbox,
        committed,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive tagged binary encoder across all Command variants"
)]
fn encode_command_into(out: &mut Vec<u8>, cmd: &Command) {
    match cmd {
        Command::Barrier => out.push(1),
        Command::Admit {
            key,
            update_id,
            payload,
        } => {
            out.push(2);
            encode_chat_key(out, key);
            put_i64(out, *update_id);
            put_bytes(out, payload);
        }
        Command::Claim { key, worker } => {
            out.push(3);
            encode_chat_key(out, key);
            encode_worker(out, *worker);
        }
        Command::Begin { key, owner, seq } => {
            out.push(4);
            encode_chat_key(out, key);
            encode_owner(out, *owner);
            put_u64(out, *seq);
        }
        Command::Finish {
            ticket,
            snapshot,
            intents,
        } => {
            out.push(5);
            encode_ticket(out, ticket);
            put_bytes(out, snapshot);
            encode_byte_list(out, intents);
        }
        Command::Ack {
            key,
            owner,
            seq,
            index,
        } => {
            out.push(6);
            encode_chat_key(out, key);
            encode_owner(out, *owner);
            put_u64(out, *seq);
            put_u64(out, *index as u64);
        }
        Command::Fail { ticket, reason } => {
            out.push(7);
            encode_ticket(out, ticket);
            put_bytes(out, reason);
        }
        Command::Drain { key, owner, to } => {
            out.push(8);
            encode_chat_key(out, key);
            encode_owner(out, *owner);
            encode_worker(out, *to);
        }
        Command::Activate {
            key,
            owner,
            to,
            done,
        } => encode_handoff_cmd(out, 9, key, *owner, Some(*to), *done),
        Command::Abort { key, owner, done } => {
            encode_handoff_cmd(out, 10, key, *owner, None, *done);
        }
        Command::Recover {
            key,
            owner,
            to,
            done,
        } => encode_handoff_cmd(out, 11, key, *owner, Some(*to), *done),
        Command::ReconfigureJoint { new_voters } => {
            out.push(12);
            encode_voter_list(out, new_voters);
        }
        Command::ReconfigureFinalize => out.push(13),
        Command::PruneReceipts {
            bot,
            entity,
            up_to_update_id_exclusive,
        } => {
            out.push(14);
            put_u64(out, *bot);
            encode_opt_entity(out, entity.as_ref());
            put_i64(out, *up_to_update_id_exclusive);
        }
        Command::Batch(commands) => {
            out.push(15);
            put_u32(out, u32::try_from(commands.len()).unwrap_or(u32::MAX));
            for inner in commands {
                encode_command_into(out, inner);
            }
        }
        Command::PruneCommitted {
            key,
            up_to_seq_exclusive,
        } => {
            out.push(16);
            encode_chat_key(out, key);
            put_u64(out, *up_to_seq_exclusive);
        }
    }
}

fn encode_byte_list(out: &mut Vec<u8>, items: &[Vec<u8>]) {
    put_u32(out, u32::try_from(items.len()).unwrap_or(u32::MAX));
    for item in items {
        put_bytes(out, item);
    }
}

fn encode_handoff_cmd(
    out: &mut Vec<u8>,
    tag: u8,
    key: &ChatKey,
    owner: Owner,
    to: Option<Worker>,
    done: u64,
) {
    out.push(tag);
    encode_chat_key(out, key);
    encode_owner(out, owner);
    if let Some(worker) = to {
        encode_worker(out, worker);
    }
    put_u64(out, done);
}

fn encode_opt_entity(out: &mut Vec<u8>, entity: Option<&(i64, String)>) {
    match entity {
        None => out.push(0),
        Some((chat, scope)) => {
            out.push(1);
            put_i64(out, *chat);
            put_str(out, scope);
        }
    }
}

fn decode_command_from(rd: &mut Reader<'_>) -> Result<Command, CodecError> {
    decode_command_inner(rd, true)
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive tagged binary decoder across all Command variants"
)]
fn decode_command_inner(rd: &mut Reader<'_>, allow_batch: bool) -> Result<Command, CodecError> {
    match rd.get_u8()? {
        1 => Ok(Command::Barrier),
        2 => Ok(Command::Admit {
            key: decode_chat_key(rd)?,
            update_id: rd.get_i64()?,
            payload: rd.get_bytes()?,
        }),
        3 => Ok(Command::Claim {
            key: decode_chat_key(rd)?,
            worker: decode_worker(rd)?,
        }),
        4 => Ok(Command::Begin {
            key: decode_chat_key(rd)?,
            owner: decode_owner(rd)?,
            seq: rd.get_u64()?,
        }),
        5 => {
            let ticket = decode_ticket(rd)?;
            let snapshot = rd.get_bytes()?;
            let count = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
            if count > MAX_INTENTS_PER_TURN {
                return Err(CodecError::Oversized);
            }
            let mut intents = Vec::with_capacity(count.min(32));
            for _ in 0..count {
                intents.push(rd.get_bytes()?);
            }
            Ok(Command::Finish {
                ticket,
                snapshot,
                intents,
            })
        }
        6 => Ok(Command::Ack {
            key: decode_chat_key(rd)?,
            owner: decode_owner(rd)?,
            seq: rd.get_u64()?,
            index: usize::try_from(rd.get_u64()?).map_err(|_| CodecError::Oversized)?,
        }),
        7 => Ok(Command::Fail {
            ticket: decode_ticket(rd)?,
            reason: rd.get_bytes()?,
        }),
        8 => Ok(Command::Drain {
            key: decode_chat_key(rd)?,
            owner: decode_owner(rd)?,
            to: decode_worker(rd)?,
        }),
        9 => Ok(Command::Activate {
            key: decode_chat_key(rd)?,
            owner: decode_owner(rd)?,
            to: decode_worker(rd)?,
            done: rd.get_u64()?,
        }),
        10 => Ok(Command::Abort {
            key: decode_chat_key(rd)?,
            owner: decode_owner(rd)?,
            done: rd.get_u64()?,
        }),
        11 => Ok(Command::Recover {
            key: decode_chat_key(rd)?,
            owner: decode_owner(rd)?,
            to: decode_worker(rd)?,
            done: rd.get_u64()?,
        }),
        12 => Ok(Command::ReconfigureJoint {
            new_voters: decode_voter_list(rd)?,
        }),
        13 => Ok(Command::ReconfigureFinalize),
        14 => {
            let bot = rd.get_u64()?;
            let entity = match rd.get_u8()? {
                0 => None,
                1 => Some((rd.get_i64()?, rd.get_str()?)),
                other => return Err(CodecError::InvalidTag(other)),
            };
            let up_to_update_id_exclusive = rd.get_i64()?;
            Ok(Command::PruneReceipts {
                bot,
                entity,
                up_to_update_id_exclusive,
            })
        }
        15 => {
            if !allow_batch {
                return Err(CodecError::InvalidTag(15));
            }
            let len = usize::try_from(rd.get_u32()?).map_err(|_| CodecError::Oversized)?;
            if len > MAX_BATCH_COMMANDS {
                return Err(CodecError::Oversized);
            }
            let mut commands = Vec::with_capacity(len.min(64));
            for _ in 0..len {
                commands.push(decode_command_inner(rd, false)?);
            }
            Ok(Command::Batch(commands))
        }
        16 => Ok(Command::PruneCommitted {
            key: decode_chat_key(rd)?,
            up_to_seq_exclusive: rd.get_u64()?,
        }),
        other => Err(CodecError::InvalidTag(other)),
    }
}

fn encode_probe(out: &mut Vec<u8>, probe: Probe) {
    match probe {
        Probe::Check(timer, worker) => {
            out.push(1);
            encode_timer_id(out, timer);
            encode_worker(out, worker);
        }
        Probe::Ping(timer, worker) => {
            out.push(2);
            encode_timer_id(out, timer);
            encode_worker(out, worker);
        }
        Probe::Pong(timer) => {
            out.push(3);
            encode_timer_id(out, timer);
        }
        Probe::Miss(timer) => {
            out.push(4);
            encode_timer_id(out, timer);
        }
    }
}

fn decode_probe(rd: &mut Reader<'_>) -> Result<Probe, CodecError> {
    match rd.get_u8()? {
        1 => Ok(Probe::Check(decode_timer_id(rd)?, decode_worker(rd)?)),
        2 => Ok(Probe::Ping(decode_timer_id(rd)?, decode_worker(rd)?)),
        3 => Ok(Probe::Pong(decode_timer_id(rd)?)),
        4 => Ok(Probe::Miss(decode_timer_id(rd)?)),
        other => Err(CodecError::InvalidTag(other)),
    }
}

fn encode_timer_id(out: &mut Vec<u8>, id: TimerId) {
    encode_worker(out, id.0);
    put_u64(out, id.1);
}

fn decode_timer_id(rd: &mut Reader<'_>) -> Result<TimerId, CodecError> {
    Ok(TimerId(decode_worker(rd)?, rd.get_u64()?))
}

fn encode_ballot(out: &mut Vec<u8>, b: Ballot) {
    put_u64(out, b.counter);
    put_u64(out, b.node);
}

fn decode_ballot(rd: &mut Reader<'_>) -> Result<Ballot, CodecError> {
    Ok(Ballot {
        counter: rd.get_u64()?,
        node: rd.get_u64()?,
    })
}

fn encode_opt_ballot(out: &mut Vec<u8>, b: Option<Ballot>) {
    match b {
        None => out.push(0),
        Some(ballot) => {
            out.push(1);
            encode_ballot(out, ballot);
        }
    }
}

fn decode_opt_ballot(rd: &mut Reader<'_>) -> Result<Option<Ballot>, CodecError> {
    match rd.get_u8()? {
        0 => Ok(None),
        1 => Ok(Some(decode_ballot(rd)?)),
        other => Err(CodecError::InvalidTag(other)),
    }
}

fn encode_chat_key(out: &mut Vec<u8>, key: &ChatKey) {
    put_u64(out, key.bot);
    put_i64(out, key.chat);
    put_str(out, &key.scope);
}

fn decode_chat_key(rd: &mut Reader<'_>) -> Result<ChatKey, CodecError> {
    Ok(ChatKey {
        bot: rd.get_u64()?,
        chat: rd.get_i64()?,
        scope: rd.get_str()?,
    })
}

fn encode_worker(out: &mut Vec<u8>, worker: Worker) {
    put_u64(out, worker.node);
    put_u64(out, worker.boot);
}

fn decode_worker(rd: &mut Reader<'_>) -> Result<Worker, CodecError> {
    Ok(Worker {
        node: rd.get_u64()?,
        boot: rd.get_u64()?,
    })
}

fn encode_owner(out: &mut Vec<u8>, owner: Owner) {
    encode_worker(out, owner.worker);
    put_u64(out, owner.epoch);
}

fn decode_owner(rd: &mut Reader<'_>) -> Result<Owner, CodecError> {
    Ok(Owner {
        worker: decode_worker(rd)?,
        epoch: rd.get_u64()?,
    })
}

fn encode_ticket(out: &mut Vec<u8>, ticket: &Ticket) {
    encode_chat_key(out, ticket.key());
    encode_owner(out, ticket.owner());
    put_u64(out, ticket.seq());
}

fn decode_ticket(rd: &mut Reader<'_>) -> Result<Ticket, CodecError> {
    Ok(Ticket::from_parts(
        decode_chat_key(rd)?,
        decode_owner(rd)?,
        rd.get_u64()?,
    ))
}

fn put_u16(out: &mut Vec<u8>, val: u16) {
    out.extend_from_slice(&val.to_be_bytes());
}

fn put_u32(out: &mut Vec<u8>, val: u32) {
    out.extend_from_slice(&val.to_be_bytes());
}

fn put_u64(out: &mut Vec<u8>, val: u64) {
    out.extend_from_slice(&val.to_be_bytes());
}

fn put_i64(out: &mut Vec<u8>, val: i64) {
    out.extend_from_slice(&val.to_be_bytes());
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put_u32(out, u32::try_from(bytes.len()).unwrap_or(u32::MAX));
    out.extend_from_slice(bytes);
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_bytes(out, s.as_bytes());
}

struct Reader<'a> {
    slice: &'a [u8],
    max_bytes: usize,
}

impl<'a> Reader<'a> {
    const fn new(slice: &'a [u8], max_bytes: usize) -> Self {
        Self { slice, max_bytes }
    }

    const fn is_empty(&self) -> bool {
        self.slice.is_empty()
    }

    fn take_fixed<const N: usize>(&mut self) -> Result<[u8; N], CodecError> {
        if self.slice.len() < N {
            return Err(CodecError::Truncated);
        }
        let (head, tail) = self.slice.split_at(N);
        self.slice = tail;
        let mut arr = [0_u8; N];
        arr.copy_from_slice(head);
        Ok(arr)
    }

    fn get_u8(&mut self) -> Result<u8, CodecError> {
        Ok(self.take_fixed::<1>()?[0])
    }

    fn get_u16(&mut self) -> Result<u16, CodecError> {
        Ok(u16::from_be_bytes(self.take_fixed::<2>()?))
    }

    fn get_u32(&mut self) -> Result<u32, CodecError> {
        Ok(u32::from_be_bytes(self.take_fixed::<4>()?))
    }

    fn get_u64(&mut self) -> Result<u64, CodecError> {
        Ok(u64::from_be_bytes(self.take_fixed::<8>()?))
    }

    fn get_i64(&mut self) -> Result<i64, CodecError> {
        Ok(i64::from_be_bytes(self.take_fixed::<8>()?))
    }

    fn get_bytes(&mut self) -> Result<Vec<u8>, CodecError> {
        let len = usize::try_from(self.get_u32()?).map_err(|_| CodecError::Oversized)?;
        if len > self.max_bytes {
            return Err(CodecError::Oversized);
        }
        if self.slice.len() < len {
            return Err(CodecError::Truncated);
        }
        let (head, tail) = self.slice.split_at(len);
        self.slice = tail;
        let mut out = vec![0_u8; len];
        out.copy_from_slice(head);
        Ok(out)
    }

    fn get_str(&mut self) -> Result<String, CodecError> {
        let raw = self.get_bytes()?;
        String::from_utf8(raw).map_err(|_| CodecError::InvalidUtf8)
    }
}

/// Helper to check whether a decoded [`Message`] is a [`Probe::Pong`] from a non-voting worker.
pub(crate) const fn is_worker_pong(message: &Message) -> bool {
    matches!(message, Message::Probe(Probe::Pong(_)))
}

/// Respond to a voter's liveness [`Probe::Ping`] from a non-voting worker process.
#[must_use]
pub fn respond_worker_probe(worker: Worker, message: &Message) -> Option<Message> {
    match *message {
        Message::Probe(Probe::Ping(ping_id, target)) if target == worker => {
            Some(Message::Probe(Probe::Pong(ping_id)))
        }
        _ => None,
    }
}

/// Helper to inspect `node` from [`Durable`].
#[must_use]
pub const fn durable_node(state: &Durable) -> NodeId {
    state.node
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_and_message_roundtrip_and_detect_corruption() {
        let mut disk = Durable::for_entities(1, [1, 2, 3], 16, 3);
        let key = ChatKey::canonical(7, 42, "v1:cs:99");
        disk.counter = 4;
        disk.promised = Some(Ballot {
            counter: 4,
            node: 2,
        });
        disk.log
            .push(Command::enqueue(key.clone(), 1, b"visit".to_vec()));
        disk.accepted = Some((
            Ballot {
                counter: 4,
                node: 2,
            },
            Command::Claim {
                key: key.clone(),
                worker: Worker { node: 4, boot: 1 },
            },
        ));
        let encoded = encode_durable(&disk);
        assert_eq!(decode_durable(&encoded, 16), Err(CodecError::Oversized));
        assert_eq!(
            decode_durable(&encoded, DEFAULT_MAX_BYTES),
            Ok(disk.clone())
        );

        // Reject inconsistent (base_slot > 0) without base_snapshot and base_config_version == 0.
        let mut missing_snap = disk.clone();
        missing_snap.base_slot = 5;
        let encoded_missing_snap = encode_durable(&missing_snap);
        assert_eq!(
            decode_durable(&encoded_missing_snap, DEFAULT_MAX_BYTES),
            Err(CodecError::InvalidMembership)
        );

        let mut zero_ver = disk;
        zero_ver.base_config_version = 0;
        let encoded_zero_ver = encode_durable(&zero_ver);
        assert_eq!(
            decode_durable(&encoded_zero_ver, DEFAULT_MAX_BYTES),
            Err(CodecError::InvalidMembership)
        );

        let mut corrupt = encoded.clone();
        corrupt[10] ^= 0x55;
        assert_eq!(
            decode_durable(&corrupt, DEFAULT_MAX_BYTES),
            Err(CodecError::ChecksumMismatch)
        );

        let mut machine = Machine::with_config(
            16,
            3,
            ReceiptScope::Bot,
            2,
            VoterConfig::joint([1, 2, 3], [2, 3, 4]),
        );
        machine.apply(&Command::Admit {
            key,
            update_id: 77,
            payload: b"hello".to_vec(),
        });
        let snap_msg = Message::InstallSnapshot(PartitionSnapshot {
            base_slot: 5,
            config_version: 2,
            config: VoterConfig::joint([1, 2, 3], [2, 3, 4]),
            machine,
        });
        let raw_msg = encode_message(&snap_msg);
        assert_eq!(decode_message(&raw_msg, DEFAULT_MAX_BYTES), Ok(snap_msg));

        for outcome in [
            Outcome::Barrier,
            Outcome::Admitted(3),
            Outcome::Duplicate(3),
            Outcome::Reconfigured { config_version: 4 },
            Outcome::ReceiptsPruned(12),
        ] {
            let raw = encode_outcome(&outcome);
            assert_eq!(decode_outcome(&raw), Ok(outcome));
        }
    }

    #[test]
    fn slice_by_4_crc32_matches_ieee_vector_and_reference() {
        fn bit_crc32(bytes: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFF_u32;
            for &byte in bytes {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }

        assert_eq!(crc32(b""), 0x0000_0000);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let sample: Vec<u8> = (0..1024_usize)
            .map(|i| u8::try_from((i.wrapping_mul(131).wrapping_add(17)) & 0xFF).unwrap_or(0))
            .collect();
        for len in 0..=67 {
            assert_eq!(
                crc32(&sample[..len]),
                bit_crc32(&sample[..len]),
                "len={len}"
            );
        }
        assert_eq!(crc32(&sample), bit_crc32(&sample));
    }
}
