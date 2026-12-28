//! Portable `#![no_std]` Sans-I/O MQTT 5.0 `QoS` 1 codec and device/gateway
//! session engine.
//!
//! Strictly separates broker-hop acknowledgments (`PUBACK`) from application
//! commit acknowledgments (`WireFrame::Ack`), validates CBOR and MQTT byte caps
//! before flash admission or packet-body allocation, preserves original application
//! command IDs across rotating MQTT packet IDs, broker session expiry, and power
//! cycles (backed by [`FlashStore`]), and enforces [`TopicAcl`] rules and backend
//! durability/stream capability guards on the gateway.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::error::Error as CoreError;
use core::fmt;
use core::str;

use relega_core::cbor::{
    CborWireError, FrameLimits, WireAck, WireEnvelope, WireFrame, WireOperation, WireSignal,
    decode_frame, encode_frame,
};
use relega_core::domain::{Address, Aggregate};
use relega_core::messaging::{
    AckStatus, AdmissionLevel, AuthPrincipal, CommandOutcome, DeliveryPolicy, MessageEnvelope,
    MessageError, MessageHost, Operation, OperationStatus, ProducerId,
};

use crate::flash::{
    FlashBackend, FlashError, FlashRecord, FlashStore, LastCommandOutcome, LastCommandRecord,
    PendingOutput,
};

/// MQTT 5.0 protocol level byte in `CONNECT`.
pub const MQTT_PROTOCOL_LEVEL_5: u8 = 5;

const PKT_CONNECT: u8 = 1;
const PKT_CONNACK: u8 = 2;
const PKT_PUBLISH: u8 = 3;
const PKT_PUBACK: u8 = 4;
const PKT_DISCONNECT: u8 = 14;

const PROP_RESPONSE_TOPIC: u8 = 0x08;
const PROP_CORRELATION_DATA: u8 = 0x09;
const PROP_SESSION_EXPIRY_INTERVAL: u8 = 0x11;

/// MQTT 5 Quality of Service level supported by this profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QoS {
    /// Fire-and-forget (used only for disposable [`Operation::Signal`] telemetry).
    AtMostOnce,
    /// Broker-hop acknowledged retryable delivery (`PUBLISH` + `PUBACK`).
    AtLeastOnce,
}

/// Resource bounds for MQTT 5 packet decoding and in-flight tracking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MqttLimits {
    /// Maximum MQTT packet remaining length accepted before allocating the body.
    pub max_packet_bytes: usize,
    /// Maximum concurrent unacknowledged in-flight packets per session.
    pub max_in_flight: usize,
    /// Inner `RLCB` CBOR frame limits.
    pub cbor_limits: FrameLimits,
}

impl Default for MqttLimits {
    fn default() -> Self {
        Self {
            max_packet_bytes: 8 * 1024,
            max_in_flight: 16,
            cbor_limits: FrameLimits::with_max_body(4 * 1024),
        }
    }
}

/// Decoded fixed header of an MQTT 5 packet validated before body allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MqttPacketHeader {
    /// 4-bit packet type nibble.
    pub packet_type: u8,
    /// 4-bit fixed header flags nibble.
    pub flags: u8,
    /// Number of bytes consumed by the fixed header + remaining-length varint.
    pub header_len: usize,
    /// Remaining body byte length declared by the packet.
    pub remaining_len: usize,
}

/// Subset of MQTT 5.0 wire packets required for device-to-gateway `QoS` 1 messaging.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MqttPacket {
    /// Client connection initiation with MQTT 5 protocol level and session expiry.
    Connect {
        /// Unique client identifier (bound to authenticated device principal).
        client_id: String,
        /// Start a fresh broker session (`clean_start`).
        clean_start: bool,
        /// Keep-alive interval in seconds.
        keep_alive_secs: u16,
        /// Optional MQTT 5 `SessionExpiryInterval` property (seconds).
        session_expiry_secs: Option<u32>,
    },
    /// Broker connection acknowledgment.
    ConnAck {
        /// Whether the broker restored prior session state.
        session_present: bool,
        /// MQTT 5 reason code (`0` = success).
        reason_code: u8,
    },
    /// Application or signal publish packet carrying an `RLCB` CBOR payload.
    Publish {
        /// Duplicate delivery flag on the current MQTT session.
        dup: bool,
        /// `QoS` 0 (disposable signal) or `QoS` 1 (retryable command/fact/ack).
        qos: QoS,
        /// MQTT topic name.
        topic: String,
        /// MQTT packet identifier (present if and only if `qos == QoS::AtLeastOnce`).
        packet_id: Option<u16>,
        /// Optional MQTT 5 `ResponseTopic` property.
        response_topic: Option<String>,
        /// Optional MQTT 5 `CorrelationData` property.
        correlation_data: Option<Vec<u8>>,
        /// Payload bytes (encoded `RLCB` CBOR frame).
        payload: Vec<u8>,
    },
    /// Broker or receiver `QoS` 1 hop acknowledgment.
    PubAck {
        /// Packet identifier matching the corresponding `PUBLISH`.
        packet_id: u16,
        /// MQTT 5 reason code (`0` = success).
        reason_code: u8,
    },
    /// Explicit disconnect with reason code.
    Disconnect {
        /// MQTT 5 reason code.
        reason_code: u8,
    },
}

/// Errors produced by the MQTT 5 codec or device/gateway session engines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mqtt5Error {
    /// Input ended before the packet header or body completed.
    Truncated,
    /// Extra unread bytes remained after the decoded packet.
    TrailingBytes {
        /// Trailing unread byte count.
        count: usize,
    },
    /// Malformed MQTT variable-byte integer.
    MalformedVarInt,
    /// Declared remaining length exceeds `max_packet_bytes` (rejected before allocation).
    Oversized {
        /// Declared byte length.
        declared: usize,
        /// Configured maximum byte length.
        max: usize,
    },
    /// Unsupported MQTT packet type or `QoS` 2 (explicitly outside this profile).
    UnsupportedPacket(u8),
    /// Non-MQTT-5 protocol version or invalid protocol name in `CONNECT`.
    UnsupportedProtocolVersion(u8),
    /// Invalid UTF-8 string or malformed property layout.
    MalformedPacket(&'static str),
    /// Device attempted to publish to or address an unauthorized topic/entity.
    UnauthorizedTopic,
    /// In-flight packet limit reached (backpressure).
    InFlightLimitReached {
        /// Configured maximum in-flight messages.
        max: usize,
    },
    /// Inner CBOR frame decode or encode error.
    Cbor(CborWireError),
    /// Underlying flash persistence error.
    Flash(FlashError),
    /// Requested durability, resumable-stream, or scheduler capability is not configured on this gateway.
    CapabilityRequired(&'static str),
    /// Device pending slot requires explicit reconciliation after a retired/unknown receipt.
    ReconciliationRequired {
        /// Unresolved pending message ID that must be reconciled before sending replacements.
        pending_message_id: u64,
    },
    /// Underlying [`MessageHost`] rejected or detected a conflict on the command.
    Message(String),
}

impl fmt::Display for Mqtt5Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("truncated MQTT 5 packet"),
            Self::TrailingBytes { count } => write!(f, "{count} trailing bytes after MQTT packet"),
            Self::MalformedVarInt => f.write_str("malformed MQTT variable-byte integer"),
            Self::Oversized { declared, max } => {
                write!(f, "MQTT packet length {declared} exceeds limit {max}")
            }
            Self::UnsupportedPacket(t) => write!(f, "unsupported MQTT packet type or QoS: {t}"),
            Self::UnsupportedProtocolVersion(v) => {
                write!(f, "unsupported MQTT protocol level: {v} (expected 5)")
            }
            Self::MalformedPacket(msg) => write!(f, "malformed MQTT 5 packet: {msg}"),
            Self::UnauthorizedTopic => f.write_str("device not authorized for topic or address"),
            Self::InFlightLimitReached { max } => {
                write!(f, "MQTT in-flight quota reached ({max})")
            }
            Self::Cbor(err) => write!(f, "CBOR payload error: {err}"),
            Self::Flash(err) => write!(f, "flash persistence error: {err}"),
            Self::CapabilityRequired(msg) => write!(f, "missing required capability: {msg}"),
            Self::ReconciliationRequired { pending_message_id } => write!(
                f,
                "pending message {pending_message_id} requires reconciliation before replacement"
            ),
            Self::Message(msg) => write!(f, "messaging error: {msg}"),
        }
    }
}

impl CoreError for Mqtt5Error {}

impl From<CborWireError> for Mqtt5Error {
    fn from(value: CborWireError) -> Self {
        Self::Cbor(value)
    }
}

impl From<FlashError> for Mqtt5Error {
    fn from(value: FlashError) -> Self {
        Self::Flash(value)
    }
}

/// Inspect the MQTT 5 fixed header and remaining-length varint **before** body allocation.
pub fn inspect_packet_header(
    buf: &[u8],
    limits: &MqttLimits,
) -> Result<MqttPacketHeader, Mqtt5Error> {
    if buf.len() < 2 {
        return Err(Mqtt5Error::Truncated);
    }
    let first = buf[0];
    let packet_type = first >> 4;
    let flags = first & 0x0F;
    let (remaining_len, varint_len) = decode_varint(&buf[1..])?;
    if remaining_len > limits.max_packet_bytes {
        return Err(Mqtt5Error::Oversized {
            declared: remaining_len,
            max: limits.max_packet_bytes,
        });
    }
    Ok(MqttPacketHeader {
        packet_type,
        flags,
        header_len: 1 + varint_len,
        remaining_len,
    })
}

/// Encode an [`MqttPacket`] into canonical MQTT 5.0 wire bytes.
pub fn encode_packet(packet: &MqttPacket, limits: &MqttLimits) -> Result<Vec<u8>, Mqtt5Error> {
    let (first_byte, body) = match packet {
        MqttPacket::Connect {
            client_id,
            clean_start,
            keep_alive_secs,
            session_expiry_secs,
        } => {
            let mut body = Vec::new();
            write_mqtt_str(&mut body, "MQTT")?;
            body.push(MQTT_PROTOCOL_LEVEL_5);
            body.push(if *clean_start { 0x02 } else { 0x00 });
            body.extend_from_slice(&keep_alive_secs.to_be_bytes());
            let mut props = Vec::new();
            if let Some(expiry) = session_expiry_secs {
                props.push(PROP_SESSION_EXPIRY_INTERVAL);
                props.extend_from_slice(&expiry.to_be_bytes());
            }
            encode_varint(&mut body, props.len())?;
            body.extend_from_slice(&props);
            write_mqtt_str(&mut body, client_id)?;
            (PKT_CONNECT << 4, body)
        }
        MqttPacket::ConnAck {
            session_present,
            reason_code,
        } => {
            let body = vec![u8::from(*session_present), *reason_code, 0];
            (PKT_CONNACK << 4, body)
        }
        MqttPacket::Publish {
            dup,
            qos,
            topic,
            packet_id,
            response_topic,
            correlation_data,
            payload,
        } => {
            let qos_bits = match qos {
                QoS::AtMostOnce => 0u8,
                QoS::AtLeastOnce => 1u8,
            };
            let dup_bit = if *dup && matches!(qos, QoS::AtLeastOnce) {
                0x08
            } else {
                0x00
            };
            let first = (PKT_PUBLISH << 4) | dup_bit | (qos_bits << 1);
            let mut body = Vec::new();
            write_mqtt_str(&mut body, topic)?;
            match (qos, packet_id) {
                (QoS::AtLeastOnce, Some(pid)) if *pid != 0 => {
                    body.extend_from_slice(&pid.to_be_bytes());
                }
                (QoS::AtMostOnce, None) => {}
                _ => return Err(Mqtt5Error::MalformedPacket("QoS/packet_id mismatch")),
            }
            let mut props = Vec::new();
            if let Some(resp) = response_topic {
                props.push(PROP_RESPONSE_TOPIC);
                write_mqtt_str(&mut props, resp)?;
            }
            if let Some(corr) = correlation_data {
                props.push(PROP_CORRELATION_DATA);
                write_mqtt_bytes(&mut props, corr)?;
            }
            encode_varint(&mut body, props.len())?;
            body.extend_from_slice(&props);
            body.extend_from_slice(payload);
            (first, body)
        }
        MqttPacket::PubAck {
            packet_id,
            reason_code,
        } => {
            let mut body = Vec::with_capacity(4);
            body.extend_from_slice(&packet_id.to_be_bytes());
            body.push(*reason_code);
            body.push(0); // empty properties
            (PKT_PUBACK << 4, body)
        }
        MqttPacket::Disconnect { reason_code } => {
            let body = vec![*reason_code, 0];
            (PKT_DISCONNECT << 4, body)
        }
    };

    if body.len() > limits.max_packet_bytes {
        return Err(Mqtt5Error::Oversized {
            declared: body.len(),
            max: limits.max_packet_bytes,
        });
    }
    let mut out = Vec::with_capacity(5 + body.len());
    out.push(first_byte);
    encode_varint(&mut out, body.len())?;
    out.extend_from_slice(&body);
    Ok(out)
}

/// Decode one complete MQTT 5.0 packet, rejecting oversized lengths before allocating body.
pub fn decode_packet(buf: &[u8], limits: &MqttLimits) -> Result<MqttPacket, Mqtt5Error> {
    let header = inspect_packet_header(buf, limits)?;
    let total =
        header
            .header_len
            .checked_add(header.remaining_len)
            .ok_or(Mqtt5Error::Oversized {
                declared: usize::MAX,
                max: limits.max_packet_bytes,
            })?;
    if buf.len() < total {
        return Err(Mqtt5Error::Truncated);
    }
    if buf.len() > total {
        return Err(Mqtt5Error::TrailingBytes {
            count: buf.len() - total,
        });
    }
    let mut cur = SliceCursor(&buf[header.header_len..total]);
    match header.packet_type {
        PKT_CONNECT => {
            if header.flags != 0 {
                return Err(Mqtt5Error::MalformedPacket("CONNECT fixed flags must be 0"));
            }
            decode_connect(&mut cur)
        }
        PKT_CONNACK => {
            if header.flags != 0 {
                return Err(Mqtt5Error::MalformedPacket("CONNACK fixed flags must be 0"));
            }
            decode_connack(&mut cur)
        }
        PKT_PUBLISH => decode_publish(header.flags, &mut cur),
        PKT_PUBACK => {
            if header.flags != 0 {
                return Err(Mqtt5Error::MalformedPacket("PUBACK fixed flags must be 0"));
            }
            decode_puback(&mut cur)
        }
        PKT_DISCONNECT => {
            if header.flags != 0 {
                return Err(Mqtt5Error::MalformedPacket(
                    "DISCONNECT fixed flags must be 0",
                ));
            }
            decode_disconnect(&mut cur)
        }
        other => Err(Mqtt5Error::UnsupportedPacket(other)),
    }
}

/// Topic and entity authorization rules binding an authenticated device to allowed addresses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicAcl {
    /// Authenticated device producer identifier.
    pub producer_id: String,
    /// Allowed target addresses.
    pub allowed_addresses: BTreeSet<Address<i64>>,
    /// Allowed publish topic prefix (for example `"relega/dev/esp32-1/"`).
    pub topic_prefix: String,
}

impl TopicAcl {
    /// Check whether `topic` and `address` are authorized for this device.
    pub fn allows(&self, topic: &str, address: Address<i64>) -> bool {
        self.allows_topic(topic) && self.allowed_addresses.contains(&address)
    }

    /// Check whether `topic` belongs to this device's authorized topic prefix
    /// without wildcards or path traversal.
    pub fn allows_topic(&self, topic: &str) -> bool {
        topic
            .strip_prefix(&self.topic_prefix)
            .is_some_and(|suffix| {
                !suffix.is_empty()
                    && !suffix.contains('#')
                    && !suffix.contains('+')
                    && !suffix.contains("..")
            })
    }
}

/// Outcome of deciding and persisting an incoming remote command on an edge device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceCommandDecision {
    /// Newly executed and committed/rejected on flash.
    Executed(LastCommandOutcome),
    /// Exact duplicate of the last persisted command; returned cached outcome without re-running.
    Duplicate(LastCommandOutcome),
}

/// Sans-I/O MQTT 5.0 `QoS` 1 device client backed by [`FlashStore`].
#[derive(Debug)]
pub struct MqttDeviceClient<B> {
    store: FlashStore<B>,
    limits: MqttLimits,
    command_topic: String,
    ack_topic: String,
    signal_topic: String,
    next_packet_id: u16,
    in_flight_packet_id: Option<u16>,
    /// True once broker `PUBACK` confirmed the hop (does NOT imply application commit!).
    broker_puback_confirmed: bool,
    /// True when the receiver reported `Unknown` / expired receipt for the current pending ID.
    reconciliation_required: bool,
}

impl<B: FlashBackend> MqttDeviceClient<B> {
    /// Construct a device client around a recovered [`FlashStore`].
    pub fn new(
        store: FlashStore<B>,
        limits: MqttLimits,
        command_topic: impl Into<String>,
        ack_topic: impl Into<String>,
        signal_topic: impl Into<String>,
    ) -> Self {
        Self {
            store,
            limits,
            command_topic: command_topic.into(),
            ack_topic: ack_topic.into(),
            signal_topic: signal_topic.into(),
            next_packet_id: 1,
            in_flight_packet_id: None,
            broker_puback_confirmed: false,
            reconciliation_required: false,
        }
    }

    /// Borrow the underlying [`FlashStore`].
    pub const fn store(&self) -> &FlashStore<B> {
        &self.store
    }

    /// Mutably borrow the underlying [`FlashStore`] (for fault injection tests).
    pub const fn store_mut(&mut self) -> &mut FlashStore<B> {
        &mut self.store
    }

    /// Consume the client and return the flash backend (simulates power loss).
    pub fn into_backend(self) -> B {
        self.store.into_backend()
    }

    /// Whether the broker confirmed `PUBACK` for the current pending output.
    pub const fn broker_puback_confirmed(&self) -> bool {
        self.broker_puback_confirmed
    }

    /// Whether the pending output requires explicit reconciliation before replacement commands.
    pub const fn needs_reconciliation(&self) -> bool {
        self.reconciliation_required
    }

    /// Pending unacknowledged application message ID currently stored in flash.
    pub fn pending_message_id(&self) -> Option<u64> {
        self.store
            .current()
            .and_then(|r| r.pending_output.as_ref())
            .map(|p| p.message_id)
    }

    /// Build an MQTT 5 `CONNECT` packet for this device.
    pub fn build_connect(
        &self,
        clean_start: bool,
        session_expiry_secs: Option<u32>,
    ) -> Result<Vec<u8>, Mqtt5Error> {
        let client_id = self
            .store
            .current()
            .ok_or(FlashError::Uninitialized)?
            .producer_id
            .clone();
        encode_packet(
            &MqttPacket::Connect {
                client_id,
                clean_start,
                keep_alive_secs: 30,
                session_expiry_secs,
            },
            &self.limits,
        )
    }

    /// Validate CBOR and MQTT packet byte bounds **before** flash admission, then
    /// commit the pending command/fact and incremented counter to flash before returning
    /// encoded MQTT `PUBLISH` wire bytes.
    ///
    /// Returns [`FlashError::PendingOutputFull`] (wrapped in [`Mqtt5Error::Flash`]) when
    /// an earlier command is still unacknowledged, or [`Mqtt5Error::ReconciliationRequired`]
    /// if the pending command received [`AckStatus::Unknown`] and must be reconciled first.
    /// Oversized commands fail without writing flash or advancing `next_message_id`.
    pub fn queue_reliable_command(
        &mut self,
        operation: WireOperation,
        payload_type: impl Into<String>,
        schema_version: u16,
        payload: Vec<u8>,
        next_state_bytes: Option<Vec<u8>>,
    ) -> Result<(u64, u16, Vec<u8>), Mqtt5Error> {
        let current = self.store.current().ok_or(FlashError::Uninitialized)?;
        if let Some(pending) = &current.pending_output {
            if self.reconciliation_required {
                return Err(Mqtt5Error::ReconciliationRequired {
                    pending_message_id: pending.message_id,
                });
            }
            return Err(Mqtt5Error::Flash(FlashError::PendingOutputFull {
                pending_message_id: pending.message_id,
            }));
        }
        let mut counter = current.counter();
        let message_id = counter
            .next_id()
            .map_err(|err| Mqtt5Error::Message(format!("{err:?}")))?;
        let pending = PendingOutput {
            message_id,
            operation,
            payload_type: payload_type.into(),
            schema_version,
            payload,
        };
        let mut next_record = current.clone();
        next_record.next_message_id = counter.peek();
        if let Some(state_bytes) = next_state_bytes {
            next_record.state_bytes = state_bytes;
        }
        next_record.pending_output = Some(pending);

        // Validate CBOR and MQTT packet byte bounds BEFORE admitting into flash so
        // oversized commands never consume the pending slot or advance the counter.
        let packet_id = self.next_packet_id;
        let pending_ref = next_record
            .pending_output
            .as_ref()
            .ok_or(FlashError::Uninitialized)?;
        let wire_bytes = self.encode_pending_for(&next_record, pending_ref, packet_id, false)?;

        // Persist to inactive flash slot BEFORE returning network bytes.
        self.store.commit(next_record)?;
        let allocated = self.alloc_packet_id();
        self.in_flight_packet_id = Some(allocated);
        self.broker_puback_confirmed = false;
        self.reconciliation_required = false;
        Ok((message_id, allocated, wire_bytes))
    }

    /// Execute and durably record an incoming remote command on an edge-owner device,
    /// persisting `last_command` and updated `state_bytes` atomically in flash.
    ///
    /// Replaying the same `(message_id, payload_bytes)` returns
    /// [`DeviceCommandDecision::Duplicate`] with the cached outcome without invoking
    /// `decide` again; reusing `message_id` with different payload bytes returns a
    /// conflict error.
    pub fn apply_remote_command<F>(
        &mut self,
        message_id: u64,
        payload_bytes: Vec<u8>,
        decide: F,
    ) -> Result<DeviceCommandDecision, Mqtt5Error>
    where
        F: FnOnce(&[u8], &[u8]) -> Result<Vec<u8>, &'static str>,
    {
        let current = self.store.current().ok_or(FlashError::Uninitialized)?;
        if let Some(last) = &current.last_command
            && last.message_id == message_id
        {
            if last.payload_bytes != payload_bytes {
                return Err(Mqtt5Error::Message(String::from("conflict")));
            }
            return Ok(DeviceCommandDecision::Duplicate(last.outcome));
        }

        let mut next_record = current.clone();
        let outcome = match decide(&current.state_bytes, &payload_bytes) {
            Ok(updated_state) => {
                next_record.state_bytes = updated_state;
                LastCommandOutcome::Committed
            }
            Err(_) => LastCommandOutcome::Rejected,
        };
        next_record.last_command = Some(LastCommandRecord {
            message_id,
            payload_bytes,
            outcome,
        });
        self.store.commit(next_record)?;
        Ok(DeviceCommandDecision::Executed(outcome))
    }

    /// Reconcile an expired or unknown pending command against authoritative receiver
    /// state, persisting `reconciled_state_bytes` and retiring the pending slot before
    /// any replacement command may be queued.
    ///
    /// Fails with [`FlashError::MismatchedAckId`] (wrapped in [`Mqtt5Error::Flash`]) if
    /// `pending_message_id` does not match the currently stored pending output.
    pub fn reconcile_pending(
        &mut self,
        pending_message_id: u64,
        reconciled_state_bytes: Vec<u8>,
    ) -> Result<u64, Mqtt5Error> {
        let current = self.store.current().ok_or(FlashError::Uninitialized)?;
        let expected = current.pending_output.as_ref().map(|p| p.message_id);
        if expected != Some(pending_message_id) {
            return Err(Mqtt5Error::Flash(FlashError::MismatchedAckId {
                expected,
                got: pending_message_id,
            }));
        }
        let mut updated = current.clone();
        updated.state_bytes = reconciled_state_bytes;
        updated.pending_output = None;
        let gen_num = self.store.commit(updated)?;
        self.in_flight_packet_id = None;
        self.broker_puback_confirmed = false;
        self.reconciliation_required = false;
        Ok(gen_num)
    }

    /// Emit a `QoS` 0 disposable signal without touching flash persistence.
    pub fn build_qos0_signal(
        &self,
        kind: impl Into<String>,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, Mqtt5Error> {
        let current = self.store.current().ok_or(FlashError::Uninitialized)?;
        let cbor = encode_frame(
            &WireFrame::Signal(WireSignal {
                target_ns: current.address.namespace,
                target_id: current.address.id,
                source: current.producer_id.clone(),
                kind: kind.into(),
                payload,
            }),
            &self.limits.cbor_limits,
        )?;
        encode_packet(
            &MqttPacket::Publish {
                dup: false,
                qos: QoS::AtMostOnce,
                topic: self.signal_topic.clone(),
                packet_id: None,
                response_topic: None,
                correlation_data: None,
                payload: cbor,
            },
            &self.limits,
        )
    }

    /// Re-emit the saved pending output from flash (after lost `PUBACK`, lost app ack,
    /// expired broker session, or reboot) under a fresh MQTT packet ID with the
    /// exact original application `message_id`.
    pub fn redeliver_pending(
        &mut self,
        same_mqtt_session: bool,
    ) -> Result<Option<(u64, u16, Vec<u8>)>, Mqtt5Error> {
        let Some(msg_id) = self.pending_message_id() else {
            return Ok(None);
        };
        if self.reconciliation_required {
            return Err(Mqtt5Error::ReconciliationRequired {
                pending_message_id: msg_id,
            });
        }
        let (packet_id, bytes) = self.emit_pending_publish(same_mqtt_session)?;
        Ok(Some((msg_id, packet_id, bytes)))
    }

    /// Handle an incoming MQTT 5 `PUBACK` from the broker.
    ///
    /// Confirms only the broker hop; the pending command stays persisted in flash
    /// until a matching application `WireFrame::Ack` arrives.
    pub fn handle_puback(&mut self, packet_bytes: &[u8]) -> Result<bool, Mqtt5Error> {
        let packet = decode_packet(packet_bytes, &self.limits)?;
        let MqttPacket::PubAck {
            packet_id,
            reason_code,
        } = packet
        else {
            return Err(Mqtt5Error::MalformedPacket("expected PUBACK"));
        };
        if reason_code == 0 && self.in_flight_packet_id == Some(packet_id) {
            self.in_flight_packet_id = None;
            self.broker_puback_confirmed = true;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Handle an incoming MQTT 5 `PUBLISH` carrying an application `WireFrame::Ack`.
    ///
    /// Ignores foreign or stale acknowledgments; retires the flash pending output
    /// only when `(target, source, message_id)` matches and the status is terminal
    /// (`Committed`, `Rejected`, or `Delivered`). When `AckStatus::Unknown` arrives
    /// for the pending ID (e.g., receiver retired the receipt), marks the pending
    /// output as requiring explicit reconciliation via [`Self::reconcile_pending`].
    pub fn handle_incoming_ack(
        &mut self,
        packet_bytes: &[u8],
    ) -> Result<(bool, Option<Vec<u8>>), Mqtt5Error> {
        let packet = decode_packet(packet_bytes, &self.limits)?;
        let MqttPacket::Publish {
            qos,
            packet_id,
            payload,
            ..
        } = packet
        else {
            return Err(Mqtt5Error::MalformedPacket("expected PUBLISH ack"));
        };
        let puback = match (qos, packet_id) {
            (QoS::AtLeastOnce, Some(pid)) => Some(encode_packet(
                &MqttPacket::PubAck {
                    packet_id: pid,
                    reason_code: 0,
                },
                &self.limits,
            )?),
            _ => None,
        };
        let frame = decode_frame(&payload, &self.limits.cbor_limits)?;
        let WireFrame::Ack(ack) = frame else {
            return Ok((false, puback));
        };
        let Some(current) = self.store.current() else {
            return Ok((false, puback));
        };
        let Some(pending) = &current.pending_output else {
            return Ok((false, puback));
        };
        let matches_identity = ack.target_ns == current.address.namespace
            && ack.target_id == current.address.id
            && ack.source == current.producer_id
            && ack.message_id == pending.message_id;
        if !matches_identity {
            return Ok((false, puback));
        }
        if matches!(ack.status, AckStatus::Unknown) {
            self.reconciliation_required = true;
            self.in_flight_packet_id = None;
            return Ok((false, puback));
        }
        let is_terminal = matches!(
            ack.status,
            AckStatus::Committed { .. } | AckStatus::Rejected { .. } | AckStatus::Delivered
        );
        if !is_terminal {
            return Ok((false, puback));
        }
        self.store.retire_pending(ack.message_id)?;
        self.in_flight_packet_id = None;
        self.broker_puback_confirmed = false;
        self.reconciliation_required = false;
        Ok((true, puback))
    }

    fn alloc_packet_id(&mut self) -> u16 {
        let id = self.next_packet_id;
        self.next_packet_id = if id == u16::MAX { 1 } else { id + 1 };
        id
    }

    fn encode_pending_for(
        &self,
        record: &FlashRecord,
        pending: &PendingOutput,
        packet_id: u16,
        dup: bool,
    ) -> Result<Vec<u8>, Mqtt5Error> {
        let msg_id = pending.message_id;
        let cbor = encode_frame(
            &WireFrame::Envelope(WireEnvelope {
                target_ns: record.address.namespace,
                target_id: record.address.id,
                source: record.producer_id.clone(),
                message_id: msg_id,
                operation: pending.operation,
                payload_type: pending.payload_type.clone(),
                schema_version: pending.schema_version,
                payload: pending.payload.clone(),
                correlation_id: None,
                causation_id: None,
                delivery_policy: Some(DeliveryPolicy::EffectivelyOnce),
            }),
            &self.limits.cbor_limits,
        )?;
        encode_packet(
            &MqttPacket::Publish {
                dup,
                qos: QoS::AtLeastOnce,
                topic: self.command_topic.clone(),
                packet_id: Some(packet_id),
                response_topic: Some(self.ack_topic.clone()),
                correlation_data: Some(msg_id.to_be_bytes().to_vec()),
                payload: cbor,
            },
            &self.limits,
        )
    }

    fn emit_pending_publish(&mut self, dup: bool) -> Result<(u16, Vec<u8>), Mqtt5Error> {
        let current = self.store.current().ok_or(FlashError::Uninitialized)?;
        let pending = current
            .pending_output
            .as_ref()
            .ok_or(FlashError::Uninitialized)?;
        let packet_id = self.next_packet_id;
        let wire = self.encode_pending_for(current, pending, packet_id, dup)?;
        let allocated = self.alloc_packet_id();
        self.in_flight_packet_id = Some(allocated);
        Ok((allocated, wire))
    }
}

/// Optional durable storage bridge allowing [`MqttGatewayReceiver`] to persist
/// commands before confirming [`AdmissionLevel::LocalDisk`] or [`AdmissionLevel::Quorum`]
/// admission.
pub trait DurableGatewaySink {
    /// Confirmed durability boundary guaranteed by this sink.
    fn admission_level(&self) -> AdmissionLevel;

    /// Durably record an incoming command before the gateway emits an ack.
    fn admit_durable(
        &mut self,
        address: Address<i64>,
        source: &str,
        message_id: u64,
        payload_type: &str,
        payload: &[u8],
    ) -> Result<u64, Mqtt5Error>;
}

/// Sans-I/O gateway receiver validating MQTT 5 packets, [`TopicAcl`] rules, and
/// durability/stream capability guards, deduplicating commands via [`MessageHost`].
pub struct MqttGatewayReceiver<A: Aggregate> {
    limits: MqttLimits,
    acl: TopicAcl,
    host: MessageHost<i64, A>,
    durable_sink: Option<Box<dyn DurableGatewaySink>>,
    supports_resumable_streams: bool,
    next_ack_packet_id: u16,
    in_flight_acks: BTreeSet<u16>,
}

/// Result produced when [`MqttGatewayReceiver`] processes an incoming MQTT 5 `PUBLISH`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayDelivery {
    /// Broker `PUBACK` bytes if the incoming publish used `QoS` 1.
    pub puback: Option<Vec<u8>>,
    /// Application `WireFrame::Ack` wrapped in a `QoS` 1 MQTT `PUBLISH` on the response topic.
    pub app_ack_publish: Option<Vec<u8>>,
    /// MQTT packet ID assigned to `app_ack_publish`, if any.
    pub ack_packet_id: Option<u16>,
    /// True if this delivery deduplicated against an existing receipt without re-running `decide`.
    pub duplicate: bool,
}

impl<A> MqttGatewayReceiver<A>
where
    A: Aggregate + Clone + Default,
    A::Command: Clone + Eq,
    A::Event: Clone + PartialEq,
    A::Rejection: Clone + PartialEq + fmt::Debug,
{
    /// Create a RAM-only gateway receiver bound to `acl` and [`MessageHost`].
    ///
    /// Durable `Tell { admission: LocalDisk | Quorum }` requests fail closed with
    /// [`Mqtt5Error::CapabilityRequired`] until a [`DurableGatewaySink`] backend is
    /// attached via [`Self::with_durable_sink`].
    pub const fn new(limits: MqttLimits, acl: TopicAcl, host: MessageHost<i64, A>) -> Self {
        Self {
            limits,
            acl,
            host,
            durable_sink: None,
            supports_resumable_streams: false,
            next_ack_packet_id: 100,
            in_flight_acks: BTreeSet::new(),
        }
    }

    /// Create a gateway receiver backed by an explicit [`DurableGatewaySink`] for
    /// durable admission claims.
    pub fn with_durable_sink(
        limits: MqttLimits,
        acl: TopicAcl,
        host: MessageHost<i64, A>,
        sink: impl DurableGatewaySink + 'static,
    ) -> Self {
        Self {
            limits,
            acl,
            host,
            durable_sink: Some(Box::new(sink)),
            supports_resumable_streams: false,
            next_ack_packet_id: 100,
            in_flight_acks: BTreeSet::new(),
        }
    }

    /// Borrow the underlying [`MessageHost`] to inspect committed aggregate state.
    pub const fn host(&self) -> &MessageHost<i64, A> {
        &self.host
    }

    /// Mutably borrow the underlying [`MessageHost`].
    pub const fn host_mut(&mut self) -> &mut MessageHost<i64, A> {
        &mut self.host
    }

    /// Number of unacknowledged gateway-to-device `QoS` 1 ack publishes currently in flight.
    pub fn in_flight(&self) -> usize {
        self.in_flight_acks.len()
    }

    /// Release an in-flight ack slot when the device confirms `PUBACK` for a gateway ack publish.
    pub fn handle_ack_puback(&mut self, packet_bytes: &[u8]) -> Result<bool, Mqtt5Error> {
        let packet = decode_packet(packet_bytes, &self.limits)?;
        let MqttPacket::PubAck {
            packet_id,
            reason_code,
        } = packet
        else {
            return Err(Mqtt5Error::MalformedPacket("expected PUBACK"));
        };
        if reason_code == 0 {
            Ok(self.in_flight_acks.remove(&packet_id))
        } else {
            Ok(false)
        }
    }

    /// Process one encoded MQTT 5 `PUBLISH` from an authenticated client (`auth_client_id`).
    pub fn receive_publish<F, E>(
        &mut self,
        auth_client_id: &str,
        packet_bytes: &[u8],
        decode_cmd: F,
        encode_event: E,
    ) -> Result<GatewayDelivery, Mqtt5Error>
    where
        F: Fn(&[u8]) -> Result<A::Command, &'static str>,
        E: Fn(&A::Event) -> Vec<u8>,
    {
        if self.in_flight_acks.len() >= self.limits.max_in_flight {
            return Err(Mqtt5Error::InFlightLimitReached {
                max: self.limits.max_in_flight,
            });
        }
        let packet = decode_packet(packet_bytes, &self.limits)?;
        let MqttPacket::Publish {
            qos,
            topic,
            packet_id,
            response_topic,
            payload,
            ..
        } = packet
        else {
            return Err(Mqtt5Error::MalformedPacket("expected PUBLISH"));
        };
        let puback = match (qos, packet_id) {
            (QoS::AtLeastOnce, Some(pid)) => Some(encode_packet(
                &MqttPacket::PubAck {
                    packet_id: pid,
                    reason_code: 0,
                },
                &self.limits,
            )?),
            _ => None,
        };

        let frame = decode_frame(&payload, &self.limits.cbor_limits)?;
        match frame {
            WireFrame::Signal(sig) => {
                let addr = Address {
                    namespace: sig.target_ns,
                    id: sig.target_id,
                };
                if auth_client_id != self.acl.producer_id
                    || sig.source != auth_client_id
                    || !self.acl.allows(&topic, addr)
                {
                    return Err(Mqtt5Error::UnauthorizedTopic);
                }
                let producer = ProducerId::try_new(auth_client_id)
                    .map_err(|_| Mqtt5Error::UnauthorizedTopic)?;
                let principal = AuthPrincipal::new(producer.clone());
                let payload_text = format!("{}B", sig.payload.len());
                self.host
                    .send_signal(&principal, addr, &producer, sig.kind, payload_text)
                    .map_err(|err| map_message_error(&err))?;
                Ok(GatewayDelivery {
                    puback,
                    app_ack_publish: None,
                    ack_packet_id: None,
                    duplicate: false,
                })
            }
            WireFrame::Envelope(env) => self.receive_envelope(
                auth_client_id,
                &topic,
                response_topic,
                puback,
                env,
                decode_cmd,
                encode_event,
            ),
            WireFrame::Ack(_) | WireFrame::StreamFact(_) => Err(Mqtt5Error::MalformedPacket(
                "unexpected frame kind on device command topic",
            )),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper unpacks decoded MQTT publish metadata"
    )]
    fn receive_envelope<F, E>(
        &mut self,
        auth_client_id: &str,
        topic: &str,
        response_topic: Option<String>,
        puback: Option<Vec<u8>>,
        env: WireEnvelope,
        decode_cmd: F,
        encode_event: E,
    ) -> Result<GatewayDelivery, Mqtt5Error>
    where
        F: Fn(&[u8]) -> Result<A::Command, &'static str>,
        E: Fn(&A::Event) -> Vec<u8>,
    {
        let addr = Address {
            namespace: env.target_ns,
            id: env.target_id,
        };
        if auth_client_id != self.acl.producer_id || !self.acl.allows(topic, addr) {
            return Err(Mqtt5Error::UnauthorizedTopic);
        }
        let reply_topic = match response_topic {
            Some(rt) => {
                if !self.acl.allows_topic(&rt) {
                    return Err(Mqtt5Error::UnauthorizedTopic);
                }
                rt
            }
            None => format!("{}ack", self.acl.topic_prefix),
        };

        let producer =
            ProducerId::try_new(auth_client_id).map_err(|_| Mqtt5Error::UnauthorizedTopic)?;
        let principal = AuthPrincipal::new(producer);
        let msg_source =
            ProducerId::try_new(env.source.clone()).map_err(|_| Mqtt5Error::UnauthorizedTopic)?;

        match env.operation {
            WireOperation::Signal => {
                if env.source != auth_client_id {
                    return Err(Mqtt5Error::Message(String::from("spoofed_source")));
                }
                self.host
                    .send_signal(
                        &principal,
                        addr,
                        &msg_source,
                        env.payload_type,
                        format!("{}B", env.payload.len()),
                    )
                    .map_err(|err| map_message_error(&err))?;
                Ok(GatewayDelivery {
                    puback,
                    app_ack_publish: None,
                    ack_packet_id: None,
                    duplicate: false,
                })
            }
            WireOperation::Query {
                min_revision,
                allow_stale,
            } => {
                if env.source != auth_client_id {
                    return Err(Mqtt5Error::Message(String::from("spoofed_source")));
                }
                let view = self
                    .host
                    .query(&addr, min_revision, allow_stale)
                    .map_err(|err| map_message_error(&err))?;
                let payload = Some(view.revision.to_be_bytes().to_vec());
                self.finish_ack_publish(
                    &reply_topic,
                    puback,
                    &env,
                    AckStatus::Delivered,
                    payload,
                    false,
                )
            }
            WireOperation::Subscribe | WireOperation::Publish => {
                if !self.supports_resumable_streams {
                    return Err(Mqtt5Error::CapabilityRequired(
                        "resumable stream capability required",
                    ));
                }
                Err(Mqtt5Error::MalformedPacket("stream operation unsupported"))
            }
            WireOperation::Schedule => Err(Mqtt5Error::CapabilityRequired(
                "durable scheduler capability required",
            )),
            WireOperation::Ask => self.handle_ask_envelope(
                &principal,
                addr,
                msg_source,
                &reply_topic,
                puback,
                &env,
                decode_cmd,
                encode_event,
            ),
            WireOperation::Tell { admission } => self.handle_tell_envelope(
                auth_client_id,
                &principal,
                addr,
                &msg_source,
                admission,
                &reply_topic,
                puback,
                &env,
                decode_cmd,
                encode_event,
            ),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper executes validated Ask admission and ack construction"
    )]
    fn handle_ask_envelope<F, E>(
        &mut self,
        principal: &AuthPrincipal,
        addr: Address<i64>,
        msg_source: ProducerId,
        reply_topic: &str,
        puback: Option<Vec<u8>>,
        env: &WireEnvelope,
        decode_cmd: F,
        encode_event: E,
    ) -> Result<GatewayDelivery, Mqtt5Error>
    where
        F: Fn(&[u8]) -> Result<A::Command, &'static str>,
        E: Fn(&A::Event) -> Vec<u8>,
    {
        let cmd = decode_cmd(&env.payload).map_err(Mqtt5Error::MalformedPacket)?;
        let envelope = MessageEnvelope::new(
            addr,
            msg_source,
            env.message_id,
            Operation::Ask,
            env.payload_type.clone(),
            env.schema_version,
            cmd,
        );
        let receipt = self
            .host
            .ask(principal, envelope)
            .map_err(|err| map_message_error(&err))?;
        let (status, ack_payload) = outcome_to_ack(&receipt.outcome, &encode_event);
        self.finish_ack_publish(
            reply_topic,
            puback,
            env,
            status,
            ack_payload,
            receipt.duplicate,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper executes validated Tell admission and ack construction"
    )]
    fn handle_tell_envelope<F, E>(
        &mut self,
        auth_client_id: &str,
        principal: &AuthPrincipal,
        addr: Address<i64>,
        msg_source: &ProducerId,
        admission: AdmissionLevel,
        reply_topic: &str,
        puback: Option<Vec<u8>>,
        env: &WireEnvelope,
        decode_cmd: F,
        encode_event: E,
    ) -> Result<GatewayDelivery, Mqtt5Error>
    where
        F: Fn(&[u8]) -> Result<A::Command, &'static str>,
        E: Fn(&A::Event) -> Vec<u8>,
    {
        let effective_level = self
            .durable_sink
            .as_ref()
            .map_or(AdmissionLevel::Memory, |sink| sink.admission_level());
        if admission > effective_level {
            return Err(Mqtt5Error::CapabilityRequired(
                "durable backend required for requested admission level",
            ));
        }
        if env.source != auth_client_id {
            return Err(Mqtt5Error::Message(String::from("spoofed_source")));
        }
        let cmd = decode_cmd(&env.payload).map_err(Mqtt5Error::MalformedPacket)?;
        if admission > AdmissionLevel::Memory
            && let Some(sink) = &mut self.durable_sink
        {
            let _ = sink.admit_durable(
                addr,
                &env.source,
                env.message_id,
                &env.payload_type,
                &env.payload,
            )?;
        }
        let envelope = MessageEnvelope::new(
            addr,
            msg_source.clone(),
            env.message_id,
            Operation::Tell { admission },
            env.payload_type.clone(),
            env.schema_version,
            cmd,
        );
        let receipt = self
            .host
            .tell(principal, envelope)
            .map_err(|err| map_message_error(&err))?;
        if !receipt.duplicate {
            let _ = self.host.process_next(&addr);
        }
        let (status, ack_payload) = match self.host.status(&addr, msg_source, env.message_id) {
            Some(OperationStatus::Completed(outcome)) => outcome_to_ack(&outcome, &encode_event),
            _ => (
                AckStatus::Accepted {
                    level: receipt.level,
                    seq: receipt.seq,
                },
                None,
            ),
        };
        self.finish_ack_publish(
            reply_topic,
            puback,
            env,
            status,
            ack_payload,
            receipt.duplicate,
        )
    }

    fn finish_ack_publish(
        &mut self,
        reply_topic: &str,
        puback: Option<Vec<u8>>,
        env: &WireEnvelope,
        status: AckStatus,
        ack_payload: Option<Vec<u8>>,
        duplicate: bool,
    ) -> Result<GatewayDelivery, Mqtt5Error> {
        let ack_cbor = encode_frame(
            &WireFrame::Ack(WireAck {
                target_ns: env.target_ns,
                target_id: env.target_id,
                source: env.source.clone(),
                message_id: env.message_id,
                status,
                payload: ack_payload,
            }),
            &self.limits.cbor_limits,
        )?;
        let ack_pid = self.next_ack_packet_id;
        self.next_ack_packet_id = if ack_pid == u16::MAX { 1 } else { ack_pid + 1 };
        let app_ack_publish = encode_packet(
            &MqttPacket::Publish {
                dup: false,
                qos: QoS::AtLeastOnce,
                topic: String::from(reply_topic),
                packet_id: Some(ack_pid),
                response_topic: None,
                correlation_data: Some(env.message_id.to_be_bytes().to_vec()),
                payload: ack_cbor,
            },
            &self.limits,
        )?;
        self.in_flight_acks.insert(ack_pid);
        Ok(GatewayDelivery {
            puback,
            app_ack_publish: Some(app_ack_publish),
            ack_packet_id: Some(ack_pid),
            duplicate,
        })
    }
}

fn outcome_to_ack<E, R, F>(
    outcome: &CommandOutcome<E, R>,
    encode_event: &F,
) -> (AckStatus, Option<Vec<u8>>)
where
    F: Fn(&E) -> Vec<u8>,
{
    match outcome {
        CommandOutcome::Committed { seq, event } => (
            AckStatus::Committed { seq: *seq },
            Some(encode_event(event)),
        ),
        CommandOutcome::Rejected { seq, .. } => (AckStatus::Rejected { seq: *seq }, None),
    }
}

fn map_message_error<R: fmt::Debug>(err: &MessageError<R>) -> Mqtt5Error {
    match err {
        MessageError::Conflict => Mqtt5Error::Message(String::from("conflict")),
        MessageError::SpoofedSource => Mqtt5Error::Message(String::from("spoofed_source")),
        MessageError::QueueFull => Mqtt5Error::Message(String::from("queue_full")),
        MessageError::UnsupportedAdmission(_) => {
            Mqtt5Error::CapabilityRequired("durable backend required for requested admission level")
        }
        other => Mqtt5Error::Message(format!("{other:?}")),
    }
}

/// Helper to initialize a virgin [`FlashStore`] for a device before first transmit.
pub fn provision_device_flash<B: FlashBackend>(
    store: &mut FlashStore<B>,
    schema_version: u16,
    address: Address<i64>,
    producer_id: impl Into<String>,
    initial_state_bytes: Vec<u8>,
) -> Result<u64, FlashError> {
    store.commit(FlashRecord {
        schema_version,
        address,
        producer_id: producer_id.into(),
        next_message_id: Some(1),
        state_bytes: initial_state_bytes,
        last_command: None,
        pending_output: None,
    })
}

fn encode_varint(out: &mut Vec<u8>, mut value: usize) -> Result<(), Mqtt5Error> {
    if value > 268_435_455 {
        return Err(Mqtt5Error::MalformedVarInt);
    }
    loop {
        let mut byte = u8::try_from(value % 128).unwrap_or(0);
        value /= 128;
        if value > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
    Ok(())
}

fn decode_varint(buf: &[u8]) -> Result<(usize, usize), Mqtt5Error> {
    let mut multiplier = 1usize;
    let mut value = 0usize;
    for (idx, &byte) in buf.iter().take(4).enumerate() {
        // MQTT 5.0 §1.5.5: variable byte integers must use the minimum byte count.
        if idx > 0 && byte == 0 {
            return Err(Mqtt5Error::MalformedVarInt);
        }
        value = value
            .checked_add(usize::from(byte & 0x7F).saturating_mul(multiplier))
            .ok_or(Mqtt5Error::MalformedVarInt)?;
        if (byte & 0x80) == 0 {
            return Ok((value, idx + 1));
        }
        multiplier = multiplier
            .checked_mul(128)
            .ok_or(Mqtt5Error::MalformedVarInt)?;
    }
    if buf.len() < 4 {
        Err(Mqtt5Error::Truncated)
    } else {
        Err(Mqtt5Error::MalformedVarInt)
    }
}

fn write_mqtt_str(out: &mut Vec<u8>, s: &str) -> Result<(), Mqtt5Error> {
    write_mqtt_bytes(out, s.as_bytes())
}

fn write_mqtt_bytes(out: &mut Vec<u8>, b: &[u8]) -> Result<(), Mqtt5Error> {
    let len = u16::try_from(b.len()).map_err(|_| Mqtt5Error::MalformedPacket("field > 65535"))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(b);
    Ok(())
}

struct SliceCursor<'a>(&'a [u8]);

impl<'a> SliceCursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Mqtt5Error> {
        if self.0.len() < n {
            return Err(Mqtt5Error::Truncated);
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, Mqtt5Error> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, Mqtt5Error> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, Mqtt5Error> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn varint(&mut self) -> Result<usize, Mqtt5Error> {
        let (val, consumed) = decode_varint(self.0)?;
        self.0 = &self.0[consumed..];
        Ok(val)
    }

    fn mqtt_bytes(&mut self) -> Result<&'a [u8], Mqtt5Error> {
        let len = usize::from(self.u16()?);
        self.take(len)
    }

    fn mqtt_str(&mut self) -> Result<String, Mqtt5Error> {
        let raw = self.mqtt_bytes()?;
        let s = str::from_utf8(raw).map_err(|_| Mqtt5Error::MalformedPacket("invalid UTF-8"))?;
        Ok(String::from(s))
    }
}

fn decode_connect(cur: &mut SliceCursor<'_>) -> Result<MqttPacket, Mqtt5Error> {
    let proto = cur.mqtt_str()?;
    if proto != "MQTT" {
        return Err(Mqtt5Error::MalformedPacket("invalid protocol name"));
    }
    let level = cur.u8()?;
    if level != MQTT_PROTOCOL_LEVEL_5 {
        return Err(Mqtt5Error::UnsupportedProtocolVersion(level));
    }
    let connect_flags = cur.u8()?;
    if (connect_flags & !0x02) != 0 {
        return Err(Mqtt5Error::MalformedPacket(
            "unsupported or reserved CONNECT flags",
        ));
    }
    let clean_start = (connect_flags & 0x02) != 0;
    let keep_alive_secs = cur.u16()?;
    let prop_len = cur.varint()?;
    let prop_bytes = cur.take(prop_len)?;
    let mut props = SliceCursor(prop_bytes);
    let mut session_expiry_secs = None;
    while !props.0.is_empty() {
        let id = props.u8()?;
        match id {
            PROP_SESSION_EXPIRY_INTERVAL => session_expiry_secs = Some(props.u32()?),
            _ => return Err(Mqtt5Error::MalformedPacket("unsupported CONNECT property")),
        }
    }
    let client_id = cur.mqtt_str()?;
    if !cur.0.is_empty() {
        return Err(Mqtt5Error::TrailingBytes { count: cur.0.len() });
    }
    Ok(MqttPacket::Connect {
        client_id,
        clean_start,
        keep_alive_secs,
        session_expiry_secs,
    })
}

fn decode_connack(cur: &mut SliceCursor<'_>) -> Result<MqttPacket, Mqtt5Error> {
    let ack_flags = cur.u8()?;
    if (ack_flags & !0x01) != 0 {
        return Err(Mqtt5Error::MalformedPacket("reserved CONNACK flags set"));
    }
    let reason_code = cur.u8()?;
    let prop_len = cur.varint()?;
    let _ = cur.take(prop_len)?;
    if !cur.0.is_empty() {
        return Err(Mqtt5Error::TrailingBytes { count: cur.0.len() });
    }
    Ok(MqttPacket::ConnAck {
        session_present: (ack_flags & 0x01) != 0,
        reason_code,
    })
}

fn decode_publish(flags: u8, cur: &mut SliceCursor<'_>) -> Result<MqttPacket, Mqtt5Error> {
    let dup = (flags & 0x08) != 0;
    let qos = match (flags >> 1) & 0x03 {
        0 => QoS::AtMostOnce,
        1 => QoS::AtLeastOnce,
        other => return Err(Mqtt5Error::UnsupportedPacket(other)),
    };
    if matches!(qos, QoS::AtMostOnce) && dup {
        return Err(Mqtt5Error::MalformedPacket(
            "QoS 0 PUBLISH must not set DUP flag",
        ));
    }
    let topic = cur.mqtt_str()?;
    let packet_id = match qos {
        QoS::AtMostOnce => None,
        QoS::AtLeastOnce => {
            let pid = cur.u16()?;
            if pid == 0 {
                return Err(Mqtt5Error::MalformedPacket("QoS 1 packet_id must be != 0"));
            }
            Some(pid)
        }
    };
    let prop_len = cur.varint()?;
    let prop_bytes = cur.take(prop_len)?;
    let mut props = SliceCursor(prop_bytes);
    let mut response_topic = None;
    let mut correlation_data = None;
    while !props.0.is_empty() {
        let id = props.u8()?;
        match id {
            PROP_RESPONSE_TOPIC => response_topic = Some(props.mqtt_str()?),
            PROP_CORRELATION_DATA => correlation_data = Some(props.mqtt_bytes()?.to_vec()),
            _ => return Err(Mqtt5Error::MalformedPacket("unsupported PUBLISH property")),
        }
    }
    let payload = cur.0.to_vec();
    Ok(MqttPacket::Publish {
        dup,
        qos,
        topic,
        packet_id,
        response_topic,
        correlation_data,
        payload,
    })
}

fn decode_puback(cur: &mut SliceCursor<'_>) -> Result<MqttPacket, Mqtt5Error> {
    let packet_id = cur.u16()?;
    if packet_id == 0 {
        return Err(Mqtt5Error::MalformedPacket("PUBACK packet_id must be != 0"));
    }
    let reason_code = if cur.0.is_empty() { 0 } else { cur.u8()? };
    if !cur.0.is_empty() {
        let prop_len = cur.varint()?;
        let _ = cur.take(prop_len)?;
    }
    if !cur.0.is_empty() {
        return Err(Mqtt5Error::TrailingBytes { count: cur.0.len() });
    }
    Ok(MqttPacket::PubAck {
        packet_id,
        reason_code,
    })
}

fn decode_disconnect(cur: &mut SliceCursor<'_>) -> Result<MqttPacket, Mqtt5Error> {
    let reason_code = if cur.0.is_empty() { 0 } else { cur.u8()? };
    if !cur.0.is_empty() {
        let prop_len = cur.varint()?;
        let _ = cur.take(prop_len)?;
    }
    if !cur.0.is_empty() {
        return Err(Mqtt5Error::TrailingBytes { count: cur.0.len() });
    }
    Ok(MqttPacket::Disconnect { reason_code })
}
