//! Portable `#![no_std]` + `alloc` device persistence and MQTT 5.0 transport profiles.
//!
//! - [`flash`]: Bounded two-slot CRC32-checksummed flash store (`RLFL`) with atomic
//!   inactive-slot writes, read-back verification, generation alternation, torn-write
//!   recovery, write-budget limits, and fail-closed refusal of unsupported schemas or
//!   unrecoverable double-slot corruption.
//! - [`mqtt5`]: Sans-I/O MQTT 5.0 `QoS` 1 packet codec and device/gateway session
//!   engine enforcing pre-allocation byte bounds, separating broker `PUBACK` from
//!   application commit acknowledgments (`WireFrame::Ack`), enforcing [`TopicAcl`] and
//!   backend capability guards, and carrying canonical `RLCB` CBOR envelopes across
//!   reconnects and reboots.

#![no_std]

extern crate alloc;

pub mod flash;
pub mod mqtt5;

pub use flash::{
    FLASH_FORMAT_VERSION, FLASH_MAGIC, FlashBackend, FlashError, FlashFault, FlashIoError,
    FlashRecord, FlashSlot, FlashStats, FlashStore, LastCommandOutcome, LastCommandRecord,
    MemoryFlash, PendingOutput,
};
pub use mqtt5::{
    DeviceCommandDecision, DurableGatewaySink, MQTT_PROTOCOL_LEVEL_5, Mqtt5Error, MqttDeviceClient,
    MqttGatewayReceiver, MqttLimits, MqttPacket, QoS, TopicAcl, decode_packet, encode_packet,
    inspect_packet_header,
};
