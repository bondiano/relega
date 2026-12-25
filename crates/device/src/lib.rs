//! Portable `#![no_std]` device persistence and transport profiles (`AC-MSG4.3`, `H5`).
//!
//! - [`flash`]: Bounded two-slot checksummed flash store (`AC-FLASH`) with atomic
//!   inactive-slot writes, generation alternation, torn-write recovery, and strict
//!   schema-version refusal.
//! - [`mqtt5`]: Sans-I/O MQTT 5.0 `QoS` 1 packet codec and device/gateway session
//!   engine separating broker `PUBACK` from application commit acknowledgments
//!   while carrying canonical `RLCB` CBOR envelopes across reconnects and reboots.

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
