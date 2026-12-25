//! Bounded binary frames (`RLCB`) and deterministic RFC 8949 §4.2.1 CBOR wire
//! profile (`AC-MSG4.2`, `AC-MSG4.5`).
//!
//! Runs under `#![no_std]` with `alloc` on top of `cbor4ii` so host services
//! and bare-metal device builds (such as ESP32-C3/C6) share identical canonical
//! wire bytes, pre-allocation frame limits, integer range checks, nesting caps,
//! and version validation.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::error::Error as CoreError;
use core::fmt;
use core::str;

use cbor4ii::core::dec::{self, Decode as _};
use cbor4ii::core::enc::Encode as _;
use cbor4ii::core::error::Never;
use cbor4ii::core::utils::BufWriter;
use cbor4ii::core::{major, marker, types};

use crate::domain::Address;
use crate::messaging::{
    AckStatus, AdmissionLevel, DeliveryPolicy, MessageEnvelope, MessageError, Operation, ProducerId,
};

/// 4-byte ASCII magic prefix identifying a bounded Relega CBOR frame.
pub const FRAME_MAGIC: [u8; 4] = *b"RLCB";

/// Fixed binary header size in bytes: `magic(4) + version(1) + flags(1) + len(4)`.
pub const HEADER_LEN: usize = 10;

/// Current wire frame version supported by this codec.
pub const WIRE_VERSION: u8 = 1;

/// Flag indicating strict RFC 8949 §4.2.1 deterministic CBOR encoding.
pub const FLAG_DETERMINISTIC: u8 = 0x01;

/// Default maximum CBOR body size in bytes (64 KiB).
pub const DEFAULT_MAX_BODY_BYTES: usize = 64 * 1024;

/// Default maximum CBOR container nesting depth.
pub const DEFAULT_MAX_DEPTH: usize = 16;

/// Default maximum total decoded CBOR items per frame.
pub const DEFAULT_MAX_ITEMS: usize = 256;

/// First integer map key reserved for forward-compatible additive optional extensions.
///
/// Keys in `0..EXTENSION_KEY_START` are core/mandatory keys; unknown keys in
/// that range fail closed before mutating state (`AC-MSG4.5`).
pub const EXTENSION_KEY_START: i64 = 100;

/// Resource and validation bounds applied before allocating body buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameLimits {
    /// Maximum permitted body length in bytes (checked from the 10-byte header).
    pub max_body_bytes: usize,
    /// Maximum container nesting depth (`Array`/`Map`).
    pub max_depth: usize,
    /// Maximum total CBOR items decoded in one frame.
    pub max_items: usize,
    /// Whether unknown integer map keys `>= EXTENSION_KEY_START` are ignored as
    /// additive forward-compatible extensions within a supported wire version.
    pub allow_unknown_extensions: bool,
}

impl Default for FrameLimits {
    fn default() -> Self {
        Self {
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            max_depth: DEFAULT_MAX_DEPTH,
            max_items: DEFAULT_MAX_ITEMS,
            allow_unknown_extensions: true,
        }
    }
}

impl FrameLimits {
    /// Create limits with an explicit body byte cap and default depth/item limits.
    pub const fn with_max_body(max_body_bytes: usize) -> Self {
        Self {
            max_body_bytes,
            max_depth: DEFAULT_MAX_DEPTH,
            max_items: DEFAULT_MAX_ITEMS,
            allow_unknown_extensions: true,
        }
    }

    /// Create strict limits rejecting unknown additive extension keys as well.
    pub const fn strict(max_body_bytes: usize) -> Self {
        Self {
            max_body_bytes,
            max_depth: DEFAULT_MAX_DEPTH,
            max_items: DEFAULT_MAX_ITEMS,
            allow_unknown_extensions: false,
        }
    }
}

/// Decoded 10-byte `RLCB` frame header validated before body allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    /// Wire protocol version.
    pub version: u8,
    /// Header flags (`FLAG_DETERMINISTIC`).
    pub flags: u8,
    /// Exact CBOR body length in bytes.
    pub body_len: u32,
}

/// Errors returned while validating, decoding, or encoding `RLCB` CBOR frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CborWireError {
    /// Input ended before the header or declared CBOR body/item finished.
    Truncated,
    /// Extra unread bytes remained after the root CBOR value.
    TrailingBytes {
        /// Number of unexpected trailing bytes.
        count: usize,
    },
    /// Outer frame magic did not match `b"RLCB"`.
    InvalidMagic([u8; 4]),
    /// Wire protocol version is unsupported by this endpoint.
    UnsupportedVersion(u8),
    /// Unknown or incompatible header flags were set.
    UnsupportedFlags(u8),
    /// Declared frame body or item size exceeds configured bounds (rejected before allocation).
    Oversized {
        /// Declared length in bytes.
        declared: usize,
        /// Configured maximum length in bytes.
        max: usize,
    },
    /// Integer or length argument was not encoded in minimal RFC 8949 §4.2.1 width.
    NonCanonicalInteger,
    /// Map keys were not sorted in RFC 8949 §4.2.1 bytewise lexicographic order.
    NonCanonicalMapOrder,
    /// Map contained a duplicate integer key.
    DuplicateMapKey(i64),
    /// Indefinite-length bytes, text, array, or map is forbidden.
    IndefiniteLengthDisallowed,
    /// Floating-point CBOR items are disallowed in deterministic binary frames.
    FloatDisallowed,
    /// CBOR semantic tag is disallowed in this profile.
    TagDisallowed(u64),
    /// Integer value falls outside the permitted `u64`/`i64` range.
    IntegerOutOfRange,
    /// CBOR text string was not valid UTF-8.
    InvalidUtf8,
    /// CBOR map used a non-integer key or unexpected type.
    InvalidMapKeyType,
    /// Unexpected CBOR major type or simple value.
    UnexpectedType(&'static str),
    /// Container nesting exceeded [`FrameLimits::max_depth`].
    NestingLimitExceeded {
        /// Configured maximum nesting depth.
        max: usize,
    },
    /// Total decoded CBOR item count exceeded [`FrameLimits::max_items`].
    ItemLimitExceeded {
        /// Configured maximum item count.
        max: usize,
    },
    /// Required integer field key was absent from the frame map.
    MissingField(i64),
    /// Unknown mandatory integer field key (`< EXTENSION_KEY_START`) was present.
    UnknownMandatoryField(i64),
    /// Enum discriminant or field value was outside the valid schema domain.
    InvalidVariant(&'static str),
    /// Low-level encoder failure (for example allocation failure).
    EncodeFailed,
}

impl fmt::Display for CborWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("truncated CBOR frame"),
            Self::TrailingBytes { count } => write!(f, "{count} unexpected trailing bytes"),
            Self::InvalidMagic(magic) => write!(f, "invalid RLCB frame magic: {magic:?}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported RLCB wire version: {v}"),
            Self::UnsupportedFlags(flags) => write!(f, "unsupported RLCB header flags: {flags:#x}"),
            Self::Oversized { declared, max } => {
                write!(f, "CBOR frame size {declared} exceeds limit {max}")
            }
            Self::NonCanonicalInteger => {
                f.write_str("non-canonical CBOR integer encoding (RFC 8949 §4.2.1)")
            }
            Self::NonCanonicalMapOrder => {
                f.write_str("non-canonical CBOR map key order (RFC 8949 §4.2.1)")
            }
            Self::DuplicateMapKey(key) => write!(f, "duplicate CBOR map key: {key}"),
            Self::IndefiniteLengthDisallowed => {
                f.write_str("indefinite-length CBOR items are disallowed")
            }
            Self::FloatDisallowed => f.write_str("floating-point CBOR items are disallowed"),
            Self::TagDisallowed(tag) => write!(f, "CBOR semantic tag {tag} is disallowed"),
            Self::IntegerOutOfRange => f.write_str("CBOR integer outside supported range"),
            Self::InvalidUtf8 => f.write_str("invalid UTF-8 in CBOR text string"),
            Self::InvalidMapKeyType => f.write_str("CBOR map key must be an integer"),
            Self::UnexpectedType(expected) => write!(f, "expected CBOR {expected}"),
            Self::NestingLimitExceeded { max } => {
                write!(f, "CBOR nesting depth exceeded limit {max}")
            }
            Self::ItemLimitExceeded { max } => write!(f, "CBOR item count exceeded limit {max}"),
            Self::MissingField(key) => write!(f, "missing required CBOR field key {key}"),
            Self::UnknownMandatoryField(key) => {
                write!(f, "unknown mandatory CBOR field key {key}")
            }
            Self::InvalidVariant(name) => write!(f, "invalid CBOR variant for {name}"),
            Self::EncodeFailed => f.write_str("CBOR encoding failed"),
        }
    }
}

impl CoreError for CborWireError {}

/// Restricted deterministic CBOR data model (no floats, tags, or indefinite items).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CborValue {
    /// Non-negative integer in `0..=u64::MAX`.
    Unsigned(u64),
    /// Negative integer in `i64::MIN..=-1`.
    Negative(i64),
    /// Definite-length byte string.
    Bytes(Vec<u8>),
    /// Definite-length UTF-8 text string.
    Text(String),
    /// Boolean value.
    Bool(bool),
    /// CBOR `null`.
    Null,
    /// Definite-length array.
    Array(Vec<Self>),
    /// Definite-length integer-keyed map in canonical RFC 8949 §4.2.1 key order.
    Map(Vec<(i64, Self)>),
}

/// Wire representation of [`Operation`] inside a [`WireEnvelope`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireOperation {
    /// `Tell` with required admission durability.
    Tell {
        /// Requested admission boundary.
        admission: AdmissionLevel,
    },
    /// `Ask` command expecting a correlated outcome.
    Ask,
    /// Read-only `Query`.
    Query {
        /// Optional minimum committed revision.
        min_revision: Option<u64>,
        /// Whether an explicitly stale read is permitted.
        allow_stale: bool,
    },
    /// `Publish` fact.
    Publish,
    /// `Subscribe` resumption.
    Subscribe,
    /// Disposable `Signal`.
    Signal,
    /// Scheduled command occurrence (`MSG5`).
    Schedule,
}

impl From<Operation> for WireOperation {
    fn from(op: Operation) -> Self {
        match op {
            Operation::Tell { admission } => Self::Tell { admission },
            Operation::Ask => Self::Ask,
            Operation::Query {
                min_revision,
                allow_stale,
            } => Self::Query {
                min_revision,
                allow_stale,
            },
            Operation::Publish => Self::Publish,
            Operation::Subscribe => Self::Subscribe,
            Operation::Signal => Self::Signal,
            Operation::Schedule => Self::Schedule,
        }
    }
}

impl From<WireOperation> for Operation {
    fn from(op: WireOperation) -> Self {
        match op {
            WireOperation::Tell { admission } => Self::Tell { admission },
            WireOperation::Ask => Self::Ask,
            WireOperation::Query {
                min_revision,
                allow_stale,
            } => Self::Query {
                min_revision,
                allow_stale,
            },
            WireOperation::Publish => Self::Publish,
            WireOperation::Subscribe => Self::Subscribe,
            WireOperation::Signal => Self::Signal,
            WireOperation::Schedule => Self::Schedule,
        }
    }
}

/// Wire representation of a multi-producer command/fact envelope (`MSG1`/`MSG4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireEnvelope {
    /// Target entity namespace.
    pub target_ns: u64,
    /// Target entity numeric key.
    pub target_id: i64,
    /// Authenticated producer identifier.
    pub source: String,
    /// Producer-scoped monotonic command ID.
    pub message_id: u64,
    /// Operation intent.
    pub operation: WireOperation,
    /// Stable payload type label.
    pub payload_type: String,
    /// Payload schema version.
    pub schema_version: u16,
    /// Opaque payload bytes.
    pub payload: Vec<u8>,
    /// Optional request/conversation correlation ID.
    pub correlation_id: Option<String>,
    /// Optional parent causation ID.
    pub causation_id: Option<String>,
    /// Optional explicit delivery policy.
    pub delivery_policy: Option<DeliveryPolicy>,
}

impl WireEnvelope {
    /// Build a wire envelope from a portable [`MessageEnvelope`].
    pub fn from_envelope(
        envelope: &MessageEnvelope<i64, Vec<u8>>,
        delivery_policy: Option<DeliveryPolicy>,
    ) -> Self {
        Self {
            target_ns: envelope.target.namespace,
            target_id: envelope.target.id,
            source: String::from(envelope.source.as_str()),
            message_id: envelope.message_id,
            operation: envelope.operation.into(),
            payload_type: envelope.payload_type.clone(),
            schema_version: envelope.schema_version,
            payload: envelope.payload.clone(),
            correlation_id: envelope.correlation_id.clone(),
            causation_id: envelope.causation_id.clone(),
            delivery_policy,
        }
    }

    /// Convert back into a validated [`MessageEnvelope`].
    pub fn try_into_envelope(self) -> Result<MessageEnvelope<i64, Vec<u8>>, MessageError<()>> {
        let source = ProducerId::try_new(self.source)?;
        let mut envelope = MessageEnvelope::new(
            Address {
                namespace: self.target_ns,
                id: self.target_id,
            },
            source,
            self.message_id,
            self.operation.into(),
            self.payload_type,
            self.schema_version,
            self.payload,
        );
        if let Some(correlation) = self.correlation_id {
            envelope = envelope.with_correlation(correlation);
        }
        if let Some(causation) = self.causation_id {
            envelope = envelope.with_causation(causation);
        }
        Ok(envelope)
    }
}

/// Application-level acknowledgment frame carried over compact binary links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireAck {
    /// Target entity namespace.
    pub target_ns: u64,
    /// Target entity numeric key.
    pub target_id: i64,
    /// Producer that originally issued `message_id`.
    pub source: String,
    /// Original application message ID.
    pub message_id: u64,
    /// Recorded acknowledgment status (`Accepted`, `Committed`, `Rejected`, `Delivered`, `Unknown`).
    pub status: AckStatus,
    /// Optional serialized reply or rejection payload.
    pub payload: Option<Vec<u8>>,
}

/// Disposable best-effort signal frame (for example `QoS` 0 telemetry or typing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireSignal {
    /// Target entity namespace.
    pub target_ns: u64,
    /// Target entity numeric key.
    pub target_id: i64,
    /// Producer identifier.
    pub source: String,
    /// Signal kind label.
    pub kind: String,
    /// Opaque signal payload bytes.
    pub payload: Vec<u8>,
}

/// Resumable committed fact frame (`MSG3`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireStreamFact {
    /// Stream identifier.
    pub stream_id: String,
    /// Strictly monotonic 1-based stream position.
    pub position: u64,
    /// Fact schema version.
    pub schema_version: u32,
    /// Serialized fact payload.
    pub payload: Vec<u8>,
}

/// Top-level payload carried inside an `RLCB` binary frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WireFrame {
    /// Command or fact submission envelope.
    Envelope(WireEnvelope),
    /// Application-level acknowledgment.
    Ack(WireAck),
    /// Ephemeral best-effort signal.
    Signal(WireSignal),
    /// Committed resumable stream fact.
    StreamFact(WireStreamFact),
}

/// Inspect and validate the 10-byte `RLCB` header **before** allocating any body buffer.
pub fn inspect_frame_header(
    header: &[u8],
    limits: &FrameLimits,
) -> Result<FrameHeader, CborWireError> {
    if header.len() < HEADER_LEN {
        return Err(CborWireError::Truncated);
    }
    let magic = [header[0], header[1], header[2], header[3]];
    if magic != FRAME_MAGIC {
        return Err(CborWireError::InvalidMagic(magic));
    }
    let version = header[4];
    if version != WIRE_VERSION {
        return Err(CborWireError::UnsupportedVersion(version));
    }
    let flags = header[5];
    if flags != FLAG_DETERMINISTIC {
        return Err(CborWireError::UnsupportedFlags(flags));
    }
    let body_len = u32::from_be_bytes([header[6], header[7], header[8], header[9]]);
    let declared = usize::try_from(body_len).map_err(|_| CborWireError::Oversized {
        declared: usize::MAX,
        max: limits.max_body_bytes,
    })?;
    if declared > limits.max_body_bytes {
        return Err(CborWireError::Oversized {
            declared,
            max: limits.max_body_bytes,
        });
    }
    Ok(FrameHeader {
        version,
        flags,
        body_len,
    })
}

/// Encode a [`WireFrame`] into a deterministic `RLCB` binary frame.
pub fn encode_frame(frame: &WireFrame, limits: &FrameLimits) -> Result<Vec<u8>, CborWireError> {
    let value = frame_to_value(frame);
    let body = encode_canonical_value(&value)?;
    if body.len() > limits.max_body_bytes {
        return Err(CborWireError::Oversized {
            declared: body.len(),
            max: limits.max_body_bytes,
        });
    }
    let body_len = u32::try_from(body.len()).map_err(|_| CborWireError::Oversized {
        declared: body.len(),
        max: limits.max_body_bytes,
    })?;
    let mut out = Vec::with_capacity(HEADER_LEN + body.len());
    out.extend_from_slice(&FRAME_MAGIC);
    out.push(WIRE_VERSION);
    out.push(FLAG_DETERMINISTIC);
    out.extend_from_slice(&body_len.to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Decode one complete `RLCB` binary frame, rejecting oversize headers before body allocation.
pub fn decode_frame(bytes: &[u8], limits: &FrameLimits) -> Result<WireFrame, CborWireError> {
    let header = inspect_frame_header(bytes, limits)?;
    let body_len = header.body_len as usize;
    let total = HEADER_LEN
        .checked_add(body_len)
        .ok_or(CborWireError::Oversized {
            declared: usize::MAX,
            max: limits.max_body_bytes,
        })?;
    if bytes.len() < total {
        return Err(CborWireError::Truncated);
    }
    if bytes.len() > total {
        return Err(CborWireError::TrailingBytes {
            count: bytes.len() - total,
        });
    }
    let body = &bytes[HEADER_LEN..total];
    let value = decode_canonical_value(body, limits)?;
    value_to_frame(value, limits)
}

/// Attempt to decode the next complete `RLCB` frame from a stream buffer.
///
/// Returns `Ok(None)` when more bytes are needed, after first rejecting invalid
/// magic, unsupported versions, or oversized lengths as soon as 10 header bytes
/// are available (without buffering the oversized body).
pub fn try_decode_stream_frame(
    buf: &[u8],
    limits: &FrameLimits,
) -> Result<Option<(WireFrame, usize)>, CborWireError> {
    if buf.len() < HEADER_LEN {
        return Ok(None);
    }
    let header = inspect_frame_header(buf, limits)?;
    let total =
        HEADER_LEN
            .checked_add(header.body_len as usize)
            .ok_or(CborWireError::Oversized {
                declared: usize::MAX,
                max: limits.max_body_bytes,
            })?;
    if buf.len() < total {
        return Ok(None);
    }
    let frame = decode_frame(&buf[..total], limits)?;
    Ok(Some((frame, total)))
}

/// Encode a [`CborValue`] into canonical RFC 8949 §4.2.1 deterministic CBOR bytes.
pub fn encode_canonical_value(value: &CborValue) -> Result<Vec<u8>, CborWireError> {
    let mut writer = BufWriter::new(Vec::new());
    encode_value_inner(value, &mut writer)?;
    Ok(writer.into_inner())
}

/// Decode canonical RFC 8949 §4.2.1 CBOR bytes under strict bounds.
pub fn decode_canonical_value(
    bytes: &[u8],
    limits: &FrameLimits,
) -> Result<CborValue, CborWireError> {
    if bytes.len() > limits.max_body_bytes {
        return Err(CborWireError::Oversized {
            declared: bytes.len(),
            max: limits.max_body_bytes,
        });
    }
    let mut reader = CanonicalReader::new(bytes, limits);
    let value = reader.decode_value(0)?;
    if !reader.remaining().is_empty() {
        return Err(CborWireError::TrailingBytes {
            count: reader.remaining().len(),
        });
    }
    Ok(value)
}

/// Compare two integer map keys using RFC 8949 §4.2.1 bytewise deterministic CBOR order.
///
/// Non-negative integers (`major 0`) sort ascending before negative integers
/// (`major 1`), which sort by increasing magnitude (`-1 < -2 < ... < i64::MIN`).
pub fn cmp_cbor_int_key(a: i64, b: i64) -> Ordering {
    match (a >= 0, b >= 0) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (true, true) => a.cmp(&b),
        (false, false) => b.cmp(&a),
    }
}

fn encode_value_inner(value: &CborValue, writer: &mut BufWriter) -> Result<(), CborWireError> {
    match value {
        CborValue::Unsigned(n) => n.encode(writer).map_err(|_| CborWireError::EncodeFailed),
        CborValue::Negative(n) => {
            if *n >= 0 {
                return Err(CborWireError::IntegerOutOfRange);
            }
            n.encode(writer).map_err(|_| CborWireError::EncodeFailed)
        }
        CborValue::Bytes(b) => types::Bytes(b.as_slice())
            .encode(writer)
            .map_err(|_| CborWireError::EncodeFailed),
        CborValue::Text(s) => s
            .as_str()
            .encode(writer)
            .map_err(|_| CborWireError::EncodeFailed),
        CborValue::Bool(b) => b.encode(writer).map_err(|_| CborWireError::EncodeFailed),
        CborValue::Null => types::Null
            .encode(writer)
            .map_err(|_| CborWireError::EncodeFailed),
        CborValue::Array(items) => {
            types::Array::bounded(items.len(), writer).map_err(|_| CborWireError::EncodeFailed)?;
            for item in items {
                encode_value_inner(item, writer)?;
            }
            Ok(())
        }
        CborValue::Map(entries) => {
            let mut sorted: Vec<(i64, &CborValue)> = entries.iter().map(|(k, v)| (*k, v)).collect();
            sorted.sort_by(|(a, _), (b, _)| cmp_cbor_int_key(*a, *b));
            for pair in sorted.windows(2) {
                if pair[0].0 == pair[1].0 {
                    return Err(CborWireError::DuplicateMapKey(pair[0].0));
                }
            }
            types::Map::bounded(sorted.len(), writer).map_err(|_| CborWireError::EncodeFailed)?;
            for (k, v) in sorted {
                k.encode(writer).map_err(|_| CborWireError::EncodeFailed)?;
                encode_value_inner(v, writer)?;
            }
            Ok(())
        }
    }
}

struct CanonicalReader<'a> {
    buf: &'a [u8],
    limits: FrameLimits,
    items: usize,
}

impl<'a> CanonicalReader<'a> {
    const fn new(buf: &'a [u8], limits: &FrameLimits) -> Self {
        Self {
            buf,
            limits: *limits,
            items: 0,
        }
    }

    const fn remaining(&self) -> &'a [u8] {
        self.buf
    }

    fn count_item(&mut self) -> Result<(), CborWireError> {
        self.items = self.items.saturating_add(1);
        if self.items > self.limits.max_items {
            return Err(CborWireError::ItemLimitExceeded {
                max: self.limits.max_items,
            });
        }
        Ok(())
    }

    fn peek(&self) -> Result<u8, CborWireError> {
        self.buf.first().copied().ok_or(CborWireError::Truncated)
    }

    fn decode_argument_canonical(&mut self) -> Result<(u8, u64), CborWireError> {
        let head = self.peek()?;
        let mt = head >> 5;
        let ai = head & 0x1f;
        if ai == 31 {
            return Err(CborWireError::IndefiniteLengthDisallowed);
        }
        if ai > 27 {
            return Err(CborWireError::UnexpectedType("valid additional info"));
        }
        let arg = match ai {
            0..=23 => {
                self.advance(1);
                u64::from(ai)
            }
            24 => {
                let raw = self.take_exact(2)?;
                let val = u64::from(raw[1]);
                if val < 24 {
                    return Err(CborWireError::NonCanonicalInteger);
                }
                val
            }
            25 => {
                let raw = self.take_exact(3)?;
                let val = u64::from(u16::from_be_bytes([raw[1], raw[2]]));
                if u8::try_from(val).is_ok() {
                    return Err(CborWireError::NonCanonicalInteger);
                }
                val
            }
            26 => {
                let raw = self.take_exact(5)?;
                let val = u64::from(u32::from_be_bytes([raw[1], raw[2], raw[3], raw[4]]));
                if u16::try_from(val).is_ok() {
                    return Err(CborWireError::NonCanonicalInteger);
                }
                val
            }
            27 => {
                let raw = self.take_exact(9)?;
                let val = u64::from_be_bytes([
                    raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7], raw[8],
                ]);
                if u32::try_from(val).is_ok() {
                    return Err(CborWireError::NonCanonicalInteger);
                }
                val
            }
            _ => unreachable!("ai <= 27 checked above"),
        };
        Ok((mt, arg))
    }

    fn take_exact(&mut self, n: usize) -> Result<&'a [u8], CborWireError> {
        if self.buf.len() < n {
            return Err(CborWireError::Truncated);
        }
        let (head, tail) = self.buf.split_at(n);
        self.buf = tail;
        Ok(head)
    }

    fn decode_int_key(&mut self) -> Result<(i64, &'a [u8]), CborWireError> {
        let start = self.buf;
        let head = self.peek()?;
        let mt = head >> 5;
        match mt {
            major::UNSIGNED => {
                let (_, v) = self.decode_argument_canonical()?;
                let key = i64::try_from(v).map_err(|_| CborWireError::IntegerOutOfRange)?;
                let consumed = start.len() - self.buf.len();
                Ok((key, &start[..consumed]))
            }
            major::NEGATIVE => {
                let (_, mag) = self.decode_argument_canonical()?;
                let key = decode_negative_i64(mag)?;
                let consumed = start.len() - self.buf.len();
                Ok((key, &start[..consumed]))
            }
            _ => Err(CborWireError::InvalidMapKeyType),
        }
    }

    fn decode_bytes_slice(&mut self) -> Result<&'a [u8], CborWireError> {
        let (_, len_u64) = self.decode_argument_canonical()?;
        let len = usize::try_from(len_u64).map_err(|_| CborWireError::Oversized {
            declared: usize::MAX,
            max: self.limits.max_body_bytes,
        })?;
        if len > self.limits.max_body_bytes {
            return Err(CborWireError::Oversized {
                declared: len,
                max: self.limits.max_body_bytes,
            });
        }
        self.take_exact(len)
    }

    fn decode_array(&mut self, depth: usize) -> Result<CborValue, CborWireError> {
        if depth >= self.limits.max_depth {
            return Err(CborWireError::NestingLimitExceeded {
                max: self.limits.max_depth,
            });
        }
        let (_, len_u64) = self.decode_argument_canonical()?;
        let len = usize::try_from(len_u64).map_err(|_| CborWireError::ItemLimitExceeded {
            max: self.limits.max_items,
        })?;
        if len > self.limits.max_items.saturating_sub(self.items) {
            return Err(CborWireError::ItemLimitExceeded {
                max: self.limits.max_items,
            });
        }
        if len > self.buf.len() {
            return Err(CborWireError::Truncated);
        }
        let mut items = Vec::with_capacity(len);
        for _ in 0..len {
            items.push(self.decode_value(depth + 1)?);
        }
        Ok(CborValue::Array(items))
    }

    fn decode_map(&mut self, depth: usize) -> Result<CborValue, CborWireError> {
        if depth >= self.limits.max_depth {
            return Err(CborWireError::NestingLimitExceeded {
                max: self.limits.max_depth,
            });
        }
        let (_, len_u64) = self.decode_argument_canonical()?;
        let len = usize::try_from(len_u64).map_err(|_| CborWireError::ItemLimitExceeded {
            max: self.limits.max_items,
        })?;
        if len > self.limits.max_items.saturating_sub(self.items) {
            return Err(CborWireError::ItemLimitExceeded {
                max: self.limits.max_items,
            });
        }
        if len.saturating_mul(2) > self.buf.len() {
            return Err(CborWireError::Truncated);
        }
        let mut entries = Vec::with_capacity(len);
        let mut prev_key_bytes: Option<&'a [u8]> = None;
        for _ in 0..len {
            let (key, key_bytes) = self.decode_int_key()?;
            if let Some(prev) = prev_key_bytes {
                match prev.cmp(key_bytes) {
                    Ordering::Equal => return Err(CborWireError::DuplicateMapKey(key)),
                    Ordering::Greater => return Err(CborWireError::NonCanonicalMapOrder),
                    Ordering::Less => {}
                }
            }
            prev_key_bytes = Some(key_bytes);
            let val = self.decode_value(depth + 1)?;
            entries.push((key, val));
        }
        Ok(CborValue::Map(entries))
    }

    fn decode_value(&mut self, depth: usize) -> Result<CborValue, CborWireError> {
        self.count_item()?;
        let head = self.peek()?;
        let mt = head >> 5;
        let ai = head & 0x1f;
        match mt {
            major::UNSIGNED => {
                let start = self.buf;
                let (_, v) = self.decode_argument_canonical()?;
                let mut verify = SliceCheckReader::new(&start[..start.len() - self.buf.len()]);
                let decoded = u64::decode(&mut verify).map_err(|_| CborWireError::Truncated)?;
                debug_assert_eq!(v, decoded);
                Ok(CborValue::Unsigned(decoded))
            }
            major::NEGATIVE => {
                let (_, mag) = self.decode_argument_canonical()?;
                Ok(CborValue::Negative(decode_negative_i64(mag)?))
            }
            major::BYTES => Ok(CborValue::Bytes(self.decode_bytes_slice()?.to_vec())),
            major::STRING => {
                let slice = self.decode_bytes_slice()?;
                let text = str::from_utf8(slice).map_err(|_| CborWireError::InvalidUtf8)?;
                Ok(CborValue::Text(String::from(text)))
            }
            major::ARRAY => self.decode_array(depth),
            major::MAP => self.decode_map(depth),
            major::TAG => {
                let (_, tag) = self.decode_argument_canonical()?;
                if tag == 2 || tag == 3 {
                    return Err(CborWireError::IntegerOutOfRange);
                }
                Err(CborWireError::TagDisallowed(tag))
            }
            major::SIMPLE => match head {
                marker::FALSE => {
                    self.advance(1);
                    Ok(CborValue::Bool(false))
                }
                marker::TRUE => {
                    self.advance(1);
                    Ok(CborValue::Bool(true))
                }
                marker::NULL => {
                    self.advance(1);
                    Ok(CborValue::Null)
                }
                marker::F16 | marker::F32 | marker::F64 => Err(CborWireError::FloatDisallowed),
                _ if ai == 31 => Err(CborWireError::IndefiniteLengthDisallowed),
                _ => Err(CborWireError::UnexpectedType("bool or null")),
            },
            _ => unreachable!("major type fits in 3 bits"),
        }
    }

    fn advance(&mut self, n: usize) {
        let len = n.min(self.buf.len());
        self.buf = &self.buf[len..];
    }
}

struct SliceCheckReader<'a>(&'a [u8]);

impl<'a> SliceCheckReader<'a> {
    const fn new(buf: &'a [u8]) -> Self {
        Self(buf)
    }
}

impl<'de> dec::Read<'de> for SliceCheckReader<'de> {
    type Error = Never;

    fn fill<'short>(
        &'short mut self,
        want: usize,
    ) -> Result<dec::Reference<'de, 'short>, Self::Error> {
        let len = self.0.len().min(want);
        Ok(dec::Reference::Long(&self.0[..len]))
    }

    fn advance(&mut self, n: usize) {
        let len = self.0.len().min(n);
        self.0 = &self.0[len..];
    }
}

fn decode_negative_i64(mag: u64) -> Result<i64, CborWireError> {
    // CBOR negative integer encodes `-1 - mag`. `i64::MIN` corresponds to `mag == i64::MAX as u64`.
    let max_mag = i64::MAX.cast_unsigned();
    if mag > max_mag {
        return Err(CborWireError::IntegerOutOfRange);
    }
    if mag == max_mag {
        return Ok(i64::MIN);
    }
    let positive = i64::try_from(mag).map_err(|_| CborWireError::IntegerOutOfRange)?;
    Ok(-1 - positive)
}

fn i64_to_value(v: i64) -> CborValue {
    if v >= 0 {
        CborValue::Unsigned(v.cast_unsigned())
    } else {
        CborValue::Negative(v)
    }
}

fn value_to_i64(v: &CborValue) -> Result<i64, CborWireError> {
    match *v {
        CborValue::Unsigned(u) => i64::try_from(u).map_err(|_| CborWireError::IntegerOutOfRange),
        CborValue::Negative(n) => Ok(n),
        _ => Err(CborWireError::UnexpectedType("i64")),
    }
}

fn value_to_u64(v: &CborValue) -> Result<u64, CborWireError> {
    match *v {
        CborValue::Unsigned(u) => Ok(u),
        CborValue::Negative(_) => Err(CborWireError::IntegerOutOfRange),
        _ => Err(CborWireError::UnexpectedType("u64")),
    }
}

fn value_to_u32(v: &CborValue) -> Result<u32, CborWireError> {
    u32::try_from(value_to_u64(v)?).map_err(|_| CborWireError::IntegerOutOfRange)
}

fn value_to_u16(v: &CborValue) -> Result<u16, CborWireError> {
    u16::try_from(value_to_u64(v)?).map_err(|_| CborWireError::IntegerOutOfRange)
}

fn value_to_string(v: CborValue) -> Result<String, CborWireError> {
    match v {
        CborValue::Text(s) => Ok(s),
        _ => Err(CborWireError::UnexpectedType("text string")),
    }
}

fn value_to_bytes(v: CborValue) -> Result<Vec<u8>, CborWireError> {
    match v {
        CborValue::Bytes(b) => Ok(b),
        _ => Err(CborWireError::UnexpectedType("byte string")),
    }
}

fn value_to_bool(v: &CborValue) -> Result<bool, CborWireError> {
    match *v {
        CborValue::Bool(b) => Ok(b),
        _ => Err(CborWireError::UnexpectedType("bool")),
    }
}

fn admission_to_u64(level: AdmissionLevel) -> u64 {
    match level {
        AdmissionLevel::Memory => 0,
        AdmissionLevel::LocalDisk => 1,
        AdmissionLevel::Quorum => 2,
    }
}

fn u64_to_admission(code: u64) -> Result<AdmissionLevel, CborWireError> {
    match code {
        0 => Ok(AdmissionLevel::Memory),
        1 => Ok(AdmissionLevel::LocalDisk),
        2 => Ok(AdmissionLevel::Quorum),
        _ => Err(CborWireError::InvalidVariant("AdmissionLevel")),
    }
}

fn policy_to_u64(policy: DeliveryPolicy) -> u64 {
    match policy {
        DeliveryPolicy::BestEffort => 0,
        DeliveryPolicy::AtLeastOnce => 1,
        DeliveryPolicy::EffectivelyOnce => 2,
    }
}

fn u64_to_policy(code: u64) -> Result<DeliveryPolicy, CborWireError> {
    match code {
        0 => Ok(DeliveryPolicy::BestEffort),
        1 => Ok(DeliveryPolicy::AtLeastOnce),
        2 => Ok(DeliveryPolicy::EffectivelyOnce),
        _ => Err(CborWireError::InvalidVariant("DeliveryPolicy")),
    }
}

fn operation_to_value(op: WireOperation) -> CborValue {
    match op {
        WireOperation::Tell { admission } => CborValue::Map(vec![
            (0, CborValue::Unsigned(1)),
            (1, CborValue::Unsigned(admission_to_u64(admission))),
        ]),
        WireOperation::Ask => CborValue::Map(vec![(0, CborValue::Unsigned(2))]),
        WireOperation::Query {
            min_revision,
            allow_stale,
        } => {
            let mut entries = vec![
                (0, CborValue::Unsigned(3)),
                (2, CborValue::Bool(allow_stale)),
            ];
            if let Some(rev) = min_revision {
                entries.push((1, CborValue::Unsigned(rev)));
            }
            CborValue::Map(entries)
        }
        WireOperation::Publish => CborValue::Map(vec![(0, CborValue::Unsigned(4))]),
        WireOperation::Subscribe => CborValue::Map(vec![(0, CborValue::Unsigned(5))]),
        WireOperation::Signal => CborValue::Map(vec![(0, CborValue::Unsigned(6))]),
        WireOperation::Schedule => CborValue::Map(vec![(0, CborValue::Unsigned(7))]),
    }
}

fn value_to_operation(v: CborValue, limits: &FrameLimits) -> Result<WireOperation, CborWireError> {
    let mut map = into_field_map(v)?;
    let kind = value_to_u64(&take_required(&mut map, 0)?)?;
    let op = match kind {
        1 => {
            let admission = u64_to_admission(value_to_u64(&take_required(&mut map, 1)?)?)?;
            WireOperation::Tell { admission }
        }
        2 => WireOperation::Ask,
        3 => {
            let min_revision = map.remove(&1).as_ref().map(value_to_u64).transpose()?;
            let allow_stale = value_to_bool(&take_required(&mut map, 2)?)?;
            WireOperation::Query {
                min_revision,
                allow_stale,
            }
        }
        4 => WireOperation::Publish,
        5 => WireOperation::Subscribe,
        6 => WireOperation::Signal,
        7 => WireOperation::Schedule,
        _ => return Err(CborWireError::InvalidVariant("WireOperation")),
    };
    reject_unknown_fields(&map, limits)?;
    Ok(op)
}

fn ack_status_to_value(status: AckStatus) -> CborValue {
    match status {
        AckStatus::Accepted { level, seq } => CborValue::Map(vec![
            (0, CborValue::Unsigned(1)),
            (1, CborValue::Unsigned(admission_to_u64(level))),
            (2, CborValue::Unsigned(seq)),
        ]),
        AckStatus::Committed { seq } => CborValue::Map(vec![
            (0, CborValue::Unsigned(2)),
            (2, CborValue::Unsigned(seq)),
        ]),
        AckStatus::Rejected { seq } => CborValue::Map(vec![
            (0, CborValue::Unsigned(3)),
            (2, CborValue::Unsigned(seq)),
        ]),
        AckStatus::Delivered => CborValue::Map(vec![(0, CborValue::Unsigned(4))]),
        AckStatus::Unknown => CborValue::Map(vec![(0, CborValue::Unsigned(5))]),
    }
}

fn value_to_ack_status(v: CborValue, limits: &FrameLimits) -> Result<AckStatus, CborWireError> {
    let mut map = into_field_map(v)?;
    let kind = value_to_u64(&take_required(&mut map, 0)?)?;
    let status = match kind {
        1 => {
            let level = u64_to_admission(value_to_u64(&take_required(&mut map, 1)?)?)?;
            let seq = value_to_u64(&take_required(&mut map, 2)?)?;
            AckStatus::Accepted { level, seq }
        }
        2 => AckStatus::Committed {
            seq: value_to_u64(&take_required(&mut map, 2)?)?,
        },
        3 => AckStatus::Rejected {
            seq: value_to_u64(&take_required(&mut map, 2)?)?,
        },
        4 => AckStatus::Delivered,
        5 => AckStatus::Unknown,
        _ => return Err(CborWireError::InvalidVariant("AckStatus")),
    };
    reject_unknown_fields(&map, limits)?;
    Ok(status)
}

fn frame_to_value(frame: &WireFrame) -> CborValue {
    match frame {
        WireFrame::Envelope(env) => {
            let mut entries = vec![
                (0, CborValue::Unsigned(1)),
                (1, CborValue::Unsigned(env.target_ns)),
                (2, i64_to_value(env.target_id)),
                (3, CborValue::Text(env.source.clone())),
                (4, CborValue::Unsigned(env.message_id)),
                (5, operation_to_value(env.operation)),
                (6, CborValue::Text(env.payload_type.clone())),
                (7, CborValue::Unsigned(u64::from(env.schema_version))),
                (8, CborValue::Bytes(env.payload.clone())),
            ];
            if let Some(correlation) = &env.correlation_id {
                entries.push((9, CborValue::Text(correlation.clone())));
            }
            if let Some(causation) = &env.causation_id {
                entries.push((10, CborValue::Text(causation.clone())));
            }
            if let Some(policy) = env.delivery_policy {
                entries.push((11, CborValue::Unsigned(policy_to_u64(policy))));
            }
            CborValue::Map(entries)
        }
        WireFrame::Ack(ack) => {
            let mut entries = vec![
                (0, CborValue::Unsigned(2)),
                (1, CborValue::Unsigned(ack.target_ns)),
                (2, i64_to_value(ack.target_id)),
                (3, CborValue::Text(ack.source.clone())),
                (4, CborValue::Unsigned(ack.message_id)),
                (5, ack_status_to_value(ack.status)),
            ];
            if let Some(payload) = &ack.payload {
                entries.push((6, CborValue::Bytes(payload.clone())));
            }
            CborValue::Map(entries)
        }
        WireFrame::Signal(sig) => CborValue::Map(vec![
            (0, CborValue::Unsigned(3)),
            (1, CborValue::Unsigned(sig.target_ns)),
            (2, i64_to_value(sig.target_id)),
            (3, CborValue::Text(sig.source.clone())),
            (4, CborValue::Text(sig.kind.clone())),
            (5, CborValue::Bytes(sig.payload.clone())),
        ]),
        WireFrame::StreamFact(fact) => CborValue::Map(vec![
            (0, CborValue::Unsigned(4)),
            (1, CborValue::Text(fact.stream_id.clone())),
            (2, CborValue::Unsigned(fact.position)),
            (3, CborValue::Unsigned(u64::from(fact.schema_version))),
            (4, CborValue::Bytes(fact.payload.clone())),
        ]),
    }
}

fn into_field_map(value: CborValue) -> Result<BTreeMap<i64, CborValue>, CborWireError> {
    let CborValue::Map(entries) = value else {
        return Err(CborWireError::UnexpectedType("map"));
    };
    let mut map = BTreeMap::new();
    for (k, v) in entries {
        if map.insert(k, v).is_some() {
            return Err(CborWireError::DuplicateMapKey(k));
        }
    }
    Ok(map)
}

fn take_required(map: &mut BTreeMap<i64, CborValue>, key: i64) -> Result<CborValue, CborWireError> {
    map.remove(&key).ok_or(CborWireError::MissingField(key))
}

fn reject_unknown_fields(
    map: &BTreeMap<i64, CborValue>,
    limits: &FrameLimits,
) -> Result<(), CborWireError> {
    for &key in map.keys() {
        if !limits.allow_unknown_extensions || key < EXTENSION_KEY_START {
            return Err(CborWireError::UnknownMandatoryField(key));
        }
    }
    Ok(())
}

fn value_to_frame(value: CborValue, limits: &FrameLimits) -> Result<WireFrame, CborWireError> {
    let mut map = into_field_map(value)?;
    let kind = value_to_u64(&take_required(&mut map, 0)?)?;
    let frame = match kind {
        1 => {
            let target_ns = value_to_u64(&take_required(&mut map, 1)?)?;
            let target_id = value_to_i64(&take_required(&mut map, 2)?)?;
            let source = take_required(&mut map, 3).and_then(value_to_string)?;
            let message_id = value_to_u64(&take_required(&mut map, 4)?)?;
            let operation =
                take_required(&mut map, 5).and_then(|v| value_to_operation(v, limits))?;
            let payload_type = take_required(&mut map, 6).and_then(value_to_string)?;
            let schema_version = value_to_u16(&take_required(&mut map, 7)?)?;
            let payload = take_required(&mut map, 8).and_then(value_to_bytes)?;
            let correlation_id = map.remove(&9).map(value_to_string).transpose()?;
            let causation_id = map.remove(&10).map(value_to_string).transpose()?;
            let delivery_policy = map
                .remove(&11)
                .map(|v| value_to_u64(&v).and_then(u64_to_policy))
                .transpose()?;
            WireFrame::Envelope(WireEnvelope {
                target_ns,
                target_id,
                source,
                message_id,
                operation,
                payload_type,
                schema_version,
                payload,
                correlation_id,
                causation_id,
                delivery_policy,
            })
        }
        2 => {
            let target_ns = value_to_u64(&take_required(&mut map, 1)?)?;
            let target_id = value_to_i64(&take_required(&mut map, 2)?)?;
            let source = take_required(&mut map, 3).and_then(value_to_string)?;
            let message_id = value_to_u64(&take_required(&mut map, 4)?)?;
            let status = take_required(&mut map, 5).and_then(|v| value_to_ack_status(v, limits))?;
            let payload = map.remove(&6).map(value_to_bytes).transpose()?;
            WireFrame::Ack(WireAck {
                target_ns,
                target_id,
                source,
                message_id,
                status,
                payload,
            })
        }
        3 => {
            let target_ns = value_to_u64(&take_required(&mut map, 1)?)?;
            let target_id = value_to_i64(&take_required(&mut map, 2)?)?;
            let source = take_required(&mut map, 3).and_then(value_to_string)?;
            let kind_str = take_required(&mut map, 4).and_then(value_to_string)?;
            let payload = take_required(&mut map, 5).and_then(value_to_bytes)?;
            WireFrame::Signal(WireSignal {
                target_ns,
                target_id,
                source,
                kind: kind_str,
                payload,
            })
        }
        4 => {
            let stream_id = take_required(&mut map, 1).and_then(value_to_string)?;
            let position = value_to_u64(&take_required(&mut map, 2)?)?;
            let schema_version = value_to_u32(&take_required(&mut map, 3)?)?;
            let payload = take_required(&mut map, 4).and_then(value_to_bytes)?;
            WireFrame::StreamFact(WireStreamFact {
                stream_id,
                position,
                schema_version,
                payload,
            })
        }
        _ => return Err(CborWireError::InvalidVariant("WireFrame")),
    };
    reject_unknown_fields(&map, limits)?;
    Ok(frame)
}

/// Shared host-and-device golden CBOR wire fixtures (`AC-MSG4.2`, `AC-MSG4.5`).
///
/// Gated behind `feature = "cbor-fixtures"` so production and bare-metal `cbor`
/// builds never compile test vectors or assertion helpers.
#[cfg(feature = "cbor-fixtures")]
pub mod fixtures {
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    use super::{
        CborValue, CborWireError, FLAG_DETERMINISTIC, FRAME_MAGIC, FrameLimits, HEADER_LEN,
        WIRE_VERSION, WireAck, WireEnvelope, WireFrame, WireOperation, WireSignal, decode_frame,
        encode_canonical_value, encode_frame, inspect_frame_header,
    };
    use crate::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy};

    /// Hand-crafted independent canonical `RLCB` frame representing a Room `Visit(3)` command
    /// (`target=(7, -42)`, `source="esp32-1"`, `message_id=42`, `operation=Tell(LocalDisk)`,
    /// `payload_type="room.visit"`, `schema_version=1`, `payload=[0, 3]`, `delivery_policy=EffectivelyOnce`).
    pub const ROOM_VISIT_ENVELOPE_BYTES: &[u8] = &[
        // 10-byte RLCB header: magic="RLCB", version=1, flags=1, body_len=46 (0x0000_002e)
        b'R', b'L', b'C', b'B', 0x01, 0x01, 0x00, 0x00, 0x00, 0x2e,
        // CBOR map of 10 pairs:
        0xaa, // 0 => 1 (Envelope)
        0x00, 0x01, // 1 => 7 (target_ns)
        0x01, 0x07, // 2 => -42 (target_id: major 1, -1 - 41 => 0x38, 0x29)
        0x02, 0x38, 0x29, // 3 => "esp32-1" (7 bytes)
        0x03, 0x67, b'e', b's', b'p', b'3', b'2', b'-', b'1', // 4 => 42 (message_id)
        0x04, 0x18, 0x2a, // 5 => {0: 1, 1: 1} (Tell { admission: LocalDisk })
        0x05, 0xa2, 0x00, 0x01, 0x01, 0x01, // 6 => "room.visit" (10 bytes)
        0x06, 0x6a, b'r', b'o', b'o', b'm', b'.', b'v', b'i', b's', b'i', b't',
        // 7 => 1 (schema_version)
        0x07, 0x01, // 8 => h'0003' (payload = Visit(3) big-endian u16)
        0x08, 0x42, 0x00, 0x03, // 11 => 2 (DeliveryPolicy::EffectivelyOnce)
        0x0b, 0x02,
    ];

    /// Expected decoded [`WireFrame`] for [`ROOM_VISIT_ENVELOPE_BYTES`].
    pub fn room_visit_envelope() -> WireFrame {
        WireFrame::Envelope(WireEnvelope {
            target_ns: 7,
            target_id: -42,
            source: String::from("esp32-1"),
            message_id: 42,
            operation: WireOperation::Tell {
                admission: AdmissionLevel::LocalDisk,
            },
            payload_type: String::from("room.visit"),
            schema_version: 1,
            payload: vec![0x00, 0x03],
            correlation_id: None,
            causation_id: None,
            delivery_policy: Some(DeliveryPolicy::EffectivelyOnce),
        })
    }

    /// Hand-crafted independent canonical `RLCB` frame for a `Committed { seq: 1 }` ack.
    pub const ROOM_COMMITTED_ACK_BYTES: &[u8] = &[
        // 10-byte RLCB header: body_len=32 (0x0000_0020)
        b'R', b'L', b'C', b'B', 0x01, 0x01, 0x00, 0x00, 0x00, 0x20,
        // CBOR map of 7 pairs:
        0xa7, // 0 => 2 (Ack)
        0x00, 0x02, // 1 => 7
        0x01, 0x07, // 2 => -42
        0x02, 0x38, 0x29, // 3 => "esp32-1"
        0x03, 0x67, b'e', b's', b'p', b'3', b'2', b'-', b'1', // 4 => 42
        0x04, 0x18, 0x2a, // 5 => {0: 2, 2: 1} (Committed { seq: 1 })
        0x05, 0xa2, 0x00, 0x02, 0x02, 0x01, // 6 => h'00000003' (total = 3)
        0x06, 0x44, 0x00, 0x00, 0x00, 0x03,
    ];

    /// Expected decoded [`WireFrame`] for [`ROOM_COMMITTED_ACK_BYTES`].
    pub fn room_committed_ack() -> WireFrame {
        WireFrame::Ack(WireAck {
            target_ns: 7,
            target_id: -42,
            source: String::from("esp32-1"),
            message_id: 42,
            status: AckStatus::Committed { seq: 1 },
            payload: Some(vec![0x00, 0x00, 0x00, 0x03]),
        })
    }

    /// Independent header declaring a 100 MiB body with zero body bytes attached.
    /// Must fail with [`CborWireError::Oversized`] during header inspection before any allocation.
    pub const OVERSIZED_HEADER_ONLY: &[u8] = &[
        b'R', b'L', b'C', b'B', 0x01, 0x01, 0x06, 0x40, 0x00, 0x00, // 104,857,600 bytes
    ];

    /// Independent frame declaring unsupported wire version `2`.
    pub const UNKNOWN_VERSION_FRAME: &[u8] = &[
        b'R', b'L', b'C', b'B', 0x02, 0x01, 0x00, 0x00, 0x00, 0x01, 0xa0,
    ];

    /// Independent signal frame with non-canonical 2-byte encoding (`0x18 0x03`) of integer `3`.
    pub const NON_CANONICAL_INT_FRAME: &[u8] = &[
        b'R', b'L', b'C', b'B', 0x01, 0x01, 0x00, 0x00, 0x00, 0x10, 0xa6, 0x00, 0x18, 0x03, 0x01,
        0x01, 0x02, 0x01, 0x03, 0x61, b'd', 0x04, 0x61, b't', 0x05, 0x40,
    ];

    /// Independent frame with CBOR map keys out of canonical order (`1` before `0`).
    pub const UNSORTED_MAP_KEYS_FRAME: &[u8] = &[
        b'R', b'L', b'C', b'B', 0x01, 0x01, 0x00, 0x00, 0x00, 0x0f, 0xa6, 0x01, 0x01, 0x00, 0x03,
        0x02, 0x01, 0x03, 0x61, b'd', 0x04, 0x61, b't', 0x05, 0x40,
    ];

    /// Independent frame with an additive v1 extension key `100` (`"ext"`).
    /// Must decode cleanly when `allow_unknown_extensions` is enabled.
    pub fn additive_extension_signal_bytes() -> Vec<u8> {
        let value = CborValue::Map(vec![
            (0, CborValue::Unsigned(3)),
            (1, CborValue::Unsigned(7)),
            (2, CborValue::Negative(-42)),
            (3, CborValue::Text(String::from("esp32-1"))),
            (4, CborValue::Text(String::from("temp"))),
            (5, CborValue::Bytes(vec![22])),
            (100, CborValue::Text(String::from("additive-v1.1"))),
        ]);
        let body = encode_canonical_value(&value).expect("valid canonical extension map");
        let len = u32::try_from(body.len()).expect("small fixture");
        let mut out = Vec::with_capacity(HEADER_LEN + body.len());
        out.extend_from_slice(&FRAME_MAGIC);
        out.push(WIRE_VERSION);
        out.push(FLAG_DETERMINISTIC);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Build a nested CBOR array of exact `depth` wrapped in an `RLCB` frame for nesting limit tests.
    pub fn nested_array_frame(depth: usize) -> Vec<u8> {
        let mut body = vec![0x81; depth];
        body.push(0x00); // unsigned 0 leaf
        let len = u32::try_from(body.len()).expect("small nested fixture");
        let mut out = Vec::with_capacity(HEADER_LEN + body.len());
        out.extend_from_slice(&FRAME_MAGIC);
        out.push(WIRE_VERSION);
        out.push(FLAG_DETERMINISTIC);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Run the shared host/device verification suite covering canonical bytes,
    /// integer bounds, nesting limits, unknown versions, truncation, and
    /// pre-allocation oversize rejection (`AC-MSG4.2`).
    pub fn verify_shared_cbor_suite() -> Result<(), CborWireError> {
        let limits = FrameLimits::default();

        // 1. Canonical golden round-trips match byte-for-byte.
        let env = room_visit_envelope();
        let encoded_env = encode_frame(&env, &limits)?;
        if encoded_env.as_slice() != ROOM_VISIT_ENVELOPE_BYTES {
            return Err(CborWireError::NonCanonicalInteger);
        }
        let decoded_env = decode_frame(ROOM_VISIT_ENVELOPE_BYTES, &limits)?;
        if decoded_env != env {
            return Err(CborWireError::InvalidVariant("room_visit_envelope"));
        }

        let ack = room_committed_ack();
        let encoded_ack = encode_frame(&ack, &limits)?;
        if encoded_ack.as_slice() != ROOM_COMMITTED_ACK_BYTES {
            return Err(CborWireError::NonCanonicalInteger);
        }
        let decoded_ack = decode_frame(ROOM_COMMITTED_ACK_BYTES, &limits)?;
        if decoded_ack != ack {
            return Err(CborWireError::InvalidVariant("room_committed_ack"));
        }

        // 2. Oversized header rejected BEFORE body allocation.
        match inspect_frame_header(OVERSIZED_HEADER_ONLY, &FrameLimits::with_max_body(1024)) {
            Err(CborWireError::Oversized {
                declared: 104_857_600,
                max: 1024,
            }) => {}
            _ => return Err(CborWireError::InvalidVariant("oversized_header")),
        }

        // 3. Unknown wire version rejected before decoding.
        match decode_frame(UNKNOWN_VERSION_FRAME, &limits) {
            Err(CborWireError::UnsupportedVersion(2)) => {}
            _ => return Err(CborWireError::InvalidVariant("unknown_version")),
        }

        // 4. Non-canonical integer and unsorted map keys rejected.
        match decode_frame(NON_CANONICAL_INT_FRAME, &limits) {
            Err(CborWireError::NonCanonicalInteger) => {}
            _ => return Err(CborWireError::InvalidVariant("non_canonical_int")),
        }
        match decode_frame(UNSORTED_MAP_KEYS_FRAME, &limits) {
            Err(CborWireError::NonCanonicalMapOrder) => {}
            _ => return Err(CborWireError::InvalidVariant("unsorted_map_keys")),
        }

        // 5. Truncated header and truncated body rejected.
        match decode_frame(&ROOM_VISIT_ENVELOPE_BYTES[..5], &limits) {
            Err(CborWireError::Truncated) => {}
            _ => return Err(CborWireError::InvalidVariant("truncated_header")),
        }
        match decode_frame(
            &ROOM_VISIT_ENVELOPE_BYTES[..ROOM_VISIT_ENVELOPE_BYTES.len() - 1],
            &limits,
        ) {
            Err(CborWireError::Truncated) => {}
            _ => return Err(CborWireError::InvalidVariant("truncated_body")),
        }

        // 6. Additive extension accepted under default limits, rejected under strict limits.
        let ext_bytes = additive_extension_signal_bytes();
        let expected_sig = WireFrame::Signal(WireSignal {
            target_ns: 7,
            target_id: -42,
            source: String::from("esp32-1"),
            kind: String::from("temp"),
            payload: vec![22],
        });
        if decode_frame(&ext_bytes, &limits)? != expected_sig {
            return Err(CborWireError::InvalidVariant("additive_extension"));
        }
        match decode_frame(&ext_bytes, &FrameLimits::strict(1024)) {
            Err(CborWireError::UnknownMandatoryField(100)) => {}
            _ => return Err(CborWireError::InvalidVariant("strict_extension")),
        }

        Ok(())
    }
}
