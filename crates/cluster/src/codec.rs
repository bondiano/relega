//! Zero-dependency `#![no_std]` versioned binary codec with CRC32 integrity
//! checks for [`Durable`] disk images, [`Message`] peer packets, [`Command`],
//! and [`Outcome`].
//!
//! Length headers are validated against configured bounds BEFORE allocating
//! buffers so malformed or oversized frames never cause unbounded allocation.

use alloc::vec;
use alloc::vec::Vec;

use crate::chat::{ChatKey, Command, Outcome, Owner, ReceiptScope, Rejection, Ticket};
use crate::protocol::{Ballot, Durable, Message, Probe, TimerId};
use crate::{NodeId, Worker};

/// Magic prefix identifying a versioned [`Durable`] replica image on disk.
pub const IMAGE_MAGIC: [u8; 4] = *b"RLCI";
/// Current format version for [`Durable`] disk images.
pub const IMAGE_VERSION: u16 = 1;

/// Magic prefix identifying a versioned cluster protocol packet payload.
pub const PACKET_MAGIC: [u8; 4] = *b"RLCP";
/// Current format version for [`Message`] packet payloads.
pub const PACKET_VERSION: u16 = 1;

/// Default hard upper bound for a single encoded payload or snapshot (4 MiB).
pub const DEFAULT_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Maximum number of log entries decoded in one disk image (safety cap).
const MAX_LOG_ENTRIES: usize = 1_000_000;

/// Maximum number of intents in a single `Finish` command.
const MAX_INTENTS_PER_TURN: usize = 4096;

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
    /// Voter group in disk image contained duplicate nodes or excluded `node`.
    InvalidMembership,
}

/// Compute standard IEEE 802.3 CRC32 without external crates.
#[must_use]
pub fn crc32(bytes: &[u8]) -> u32 {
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

/// Encode a complete [`Durable`] voter image with magic, version, and trailing CRC32.
#[must_use]
pub fn encode_durable(state: &Durable) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.extend_from_slice(&IMAGE_MAGIC);
    put_u16(&mut out, IMAGE_VERSION);
    put_u64(&mut out, state.node);
    for voter in state.voters {
        put_u64(&mut out, voter);
    }
    out.push(match state.scope {
        ReceiptScope::Bot => 0,
        ReceiptScope::Entity => 1,
    });
    put_u64(&mut out, state.capacity as u64);
    put_u32(&mut out, state.max_attempts);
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
    let voters = [rd.get_u64()?, rd.get_u64()?, rd.get_u64()?];
    let [a, b, c] = voters;
    if a == b || b == c || a == c || !voters.contains(&node) {
        return Err(CodecError::InvalidMembership);
    }
    let scope = match rd.get_u8()? {
        0 => ReceiptScope::Bot,
        1 => ReceiptScope::Entity,
        other => return Err(CodecError::InvalidTag(other)),
    };
    let capacity = usize::try_from(rd.get_u64()?).map_err(|_| CodecError::Oversized)?;
    let max_attempts = rd.get_u32()?;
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
        voters,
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
        other => return Err(CodecError::InvalidTag(other)),
    };
    if !rd.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    Ok(msg)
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
pub fn encode_outcome(outcome: Outcome) -> Vec<u8> {
    let mut out = Vec::with_capacity(48);
    match outcome {
        Outcome::Barrier => out.push(1),
        Outcome::Admitted(seq) => {
            out.push(2);
            put_u64(&mut out, seq);
        }
        Outcome::Owned(owner) => {
            out.push(3);
            encode_owner(&mut out, owner);
        }
        Outcome::Begun(ticket) => {
            out.push(4);
            encode_ticket(&mut out, ticket);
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
    }
    out
}

/// Decode an [`Outcome`].
pub fn decode_outcome(bytes: &[u8]) -> Result<Outcome, CodecError> {
    let mut rd = Reader::new(bytes, 128);
    let outcome = match rd.get_u8()? {
        1 => Outcome::Barrier,
        2 => Outcome::Admitted(rd.get_u64()?),
        3 => Outcome::Owned(decode_owner(&mut rd)?),
        4 => Outcome::Begun(decode_ticket(&mut rd)?),
        5 => Outcome::Finished,
        6 => Outcome::Acknowledged,
        7 => Outcome::Draining,
        8 => Outcome::Rejected(match rd.get_u8()? {
            1 => Rejection::Full,
            2 => Rejection::ConflictingUpdate,
            3 => Rejection::Stale,
            4 => Rejection::Exhausted,
            other => return Err(CodecError::InvalidTag(other)),
        }),
        other => return Err(CodecError::InvalidTag(other)),
    };
    if !rd.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    Ok(outcome)
}

fn encode_command_into(out: &mut Vec<u8>, cmd: &Command) {
    match cmd {
        Command::Barrier => out.push(1),
        Command::Admit {
            key,
            update_id,
            payload,
        } => {
            out.push(2);
            encode_chat_key(out, *key);
            put_i64(out, *update_id);
            put_bytes(out, payload);
        }
        Command::Claim { key, worker } => {
            out.push(3);
            encode_chat_key(out, *key);
            encode_worker(out, *worker);
        }
        Command::Begin { key, owner, seq } => {
            out.push(4);
            encode_chat_key(out, *key);
            encode_owner(out, *owner);
            put_u64(out, *seq);
        }
        Command::Finish {
            ticket,
            snapshot,
            intents,
        } => {
            out.push(5);
            encode_ticket(out, *ticket);
            put_bytes(out, snapshot);
            put_u32(out, u32::try_from(intents.len()).unwrap_or(u32::MAX));
            for intent in intents {
                put_bytes(out, intent);
            }
        }
        Command::Ack {
            key,
            owner,
            seq,
            index,
        } => {
            out.push(6);
            encode_chat_key(out, *key);
            encode_owner(out, *owner);
            put_u64(out, *seq);
            put_u64(out, *index as u64);
        }
        Command::Fail { ticket, reason } => {
            out.push(7);
            encode_ticket(out, *ticket);
            put_bytes(out, reason);
        }
        Command::Drain { key, owner, to } => {
            out.push(8);
            encode_chat_key(out, *key);
            encode_owner(out, *owner);
            encode_worker(out, *to);
        }
        Command::Activate {
            key,
            owner,
            to,
            done,
        } => {
            out.push(9);
            encode_chat_key(out, *key);
            encode_owner(out, *owner);
            encode_worker(out, *to);
            put_u64(out, *done);
        }
        Command::Abort { key, owner, done } => {
            out.push(10);
            encode_chat_key(out, *key);
            encode_owner(out, *owner);
            put_u64(out, *done);
        }
        Command::Recover {
            key,
            owner,
            to,
            done,
        } => {
            out.push(11);
            encode_chat_key(out, *key);
            encode_owner(out, *owner);
            encode_worker(out, *to);
            put_u64(out, *done);
        }
    }
}

fn decode_command_from(rd: &mut Reader<'_>) -> Result<Command, CodecError> {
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

fn encode_chat_key(out: &mut Vec<u8>, key: ChatKey) {
    put_u64(out, key.bot);
    put_i64(out, key.chat);
}

fn decode_chat_key(rd: &mut Reader<'_>) -> Result<ChatKey, CodecError> {
    Ok(ChatKey {
        bot: rd.get_u64()?,
        chat: rd.get_i64()?,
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

fn encode_ticket(out: &mut Vec<u8>, ticket: Ticket) {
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
}

/// Helper to check whether a decoded [`Message`] is a [`Probe::Pong`] from a non-voting worker.
pub(crate) const fn is_worker_pong(message: &Message) -> bool {
    matches!(message, Message::Probe(Probe::Pong(_)))
}

/// Respond to a voter's liveness [`Probe::Ping`] from a non-voting worker process (`R5`).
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
pub const fn durable_node(state: &Durable) -> NodeId {
    state.node
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    #[test]
    fn durable_and_message_roundtrip_and_detect_corruption() {
        let mut disk = Durable::for_entities(1, [1, 2, 3], 16, 3);
        let key = ChatKey::entity(7, 42);
        disk.counter = 4;
        disk.promised = Some(Ballot {
            counter: 4,
            node: 2,
        });
        disk.log.push(Command::enqueue(key, 1, b"visit".to_vec()));
        disk.accepted = Some((
            Ballot {
                counter: 4,
                node: 2,
            },
            Command::Claim {
                key,
                worker: Worker { node: 4, boot: 1 },
            },
        ));

        let encoded = encode_durable(&disk);
        let decoded = decode_durable(&encoded, DEFAULT_MAX_BYTES).expect("decode durable");
        assert_eq!(decoded, disk);

        // Corrupt one byte -> ChecksumMismatch (never silently returns an empty voter).
        let mut corrupted = encoded.clone();
        corrupted[10] ^= 0xFF;
        assert_eq!(
            decode_durable(&corrupted, DEFAULT_MAX_BYTES),
            Err(CodecError::ChecksumMismatch)
        );

        // Oversized length rejected before allocation.
        assert_eq!(decode_durable(&encoded, 16), Err(CodecError::Oversized));

        let pkt = Message::Accept {
            slot: 3,
            ballot: Ballot {
                counter: 5,
                node: 1,
            },
            command: Command::Finish {
                ticket: Ticket::from_parts(
                    key,
                    Owner {
                        worker: Worker { node: 4, boot: 2 },
                        epoch: 3,
                    },
                    1,
                ),
                snapshot: b"snap".to_vec(),
                intents: vec![b"reply-1".to_vec()],
            },
        };
        let pkt_bytes = encode_message(&pkt);
        assert_eq!(
            decode_message(&pkt_bytes, DEFAULT_MAX_BYTES).expect("decode message"),
            pkt
        );
    }
}
