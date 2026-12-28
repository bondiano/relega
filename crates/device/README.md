# `relega-device`

Portable `#![no_std]` + `alloc` device persistence and Sans-I/O MQTT 5.0 `QoS` 1 session engine for constrained microcontrollers and host gateways.

Guides: [Embedded & ESP32](../../docs/esp32.md) ([roles](../../docs/esp32.md#roles) · [flash & MQTT](../../docs/esp32.md#flash) · [builds](../../docs/esp32.md#builds)) · [Messaging & recovery](../../docs/messaging.md) ([transports](../../docs/messaging.md#transports) · [acknowledgments](../../docs/messaging.md#acknowledgments))

## Modules and contracts

### [`flash`](src/flash.rs) — Bounded two-slot checksummed `FlashStore`

- **Image format (`RLFL`):** Alternates generations across two fixed-capacity slots (`FlashSlot::A` and `FlashSlot::B`), storing schema version, entity `Address`, producer identity, monotonic `next_message_id` counter, aggregate `state_bytes`, latest `LastCommandRecord`, and at most one `PendingOutput`.
- **Atomic inactive-slot commit:** `FlashStore::commit` enforces `max_schema_version`, optional `max_writes` wear budgets, and `FlashBackend::slot_capacity`, writes `generation + 1` into the inactive slot, and performs a CRC32 read-back verification before flipping the active slot.
- **Fail-closed recovery:** `FlashStore::recover` distinguishes virgin flash (`0xFF`), a torn write in one slot (recovering the intact sibling), `FlashError::UnsupportedSchema` (newer format or application schema version), and `FlashError::UnrecoverableCorruption` (both slots damaged — refuses silent counter reset).
- **Fault simulation:** `MemoryFlash` provides `FlashFault::TornWrite` and `FlashFault::PartitionFull` for deterministic host power-cut tests.

### [`mqtt5`](src/mqtt5.rs) — Sans-I/O MQTT 5.0 `QoS` 1 client and gateway

- **Strict wire codec:** Encodes and decodes MQTT 5.0 `CONNECT`, `CONNACK`, `PUBLISH` (`QoS` 0 and `QoS` 1), `PUBACK`, and `DISCONNECT`. `inspect_packet_header` validates fixed-header flags, minimal variable-byte integers, and `MqttLimits::max_packet_bytes` *before* allocating packet bodies; `QoS` 2 and non-MQTT-5 protocol levels are rejected.
- **`MqttDeviceClient`:** Backs outbound device commands with `FlashStore`. Validates inner `RLCB` CBOR and outer MQTT packet byte limits *before* flash admission so oversized commands never consume the pending slot or advance `next_message_id`. Strictly separates broker-hop `PUBACK` (`handle_puback`) from end-to-end application acknowledgments (`handle_incoming_ack` carrying `WireFrame::Ack`): the pending command remains in flash across broker session expiry and reboots until a matching terminal application ack arrives, or is explicitly retired via `reconcile_pending` after `AckStatus::Unknown`. Supports edge-owner incoming command deduplication (`apply_remote_command`) and zero-flash `QoS` 0 signals (`build_qos0_signal`).
- **`MqttGatewayReceiver`:** Validates incoming MQTT 5 packets, enforces `TopicAcl` on both publish topics and `response_topic` (rejecting wildcards and path traversal), checks authenticated `producer_id` against envelope/signal sources, preserves `WireOperation` semantics (`Tell`, `Ask`, `Query`, `Signal`), deduplicates via `MessageHost`, tracks gateway-to-device `QoS` 1 acks organically against `max_in_flight`, and refuses unsupported durability or capability claims (`DurableGatewaySink` for `LocalDisk`/`Quorum` admission, resumable streams, and durable schedules).

## Host verification and cross-compilation

```sh
cargo test --locked -p relega-device
cargo build --locked --release -p relega-device --target riscv32imc-unknown-none-elf
cargo build --locked --release -p relega-device --target riscv32imac-unknown-none-elf
```

See [ESP32 builds](../../docs/esp32.md#builds) for classic Xtensa ESP32 (`xtensa-esp32-none-elf`) cross-compilation commands.

> **Evidence boundary (host vs. physical hardware):** Host tests and CI cross-builds verify `#![no_std]` compilation, ABI compatibility, strict MQTT 5 / CBOR wire conformance, simulated `MemoryFlash` power-cut recovery, and `PUBACK` vs. application-ack separation. They do **not** run on physical ESP32 silicon or exercise real SPI/NVS flash wear, Wi-Fi/TLS peak heap, or hardware brownout timing; measure binary size, stack/heap headroom, and physical power-loss recovery on target hardware directly.
