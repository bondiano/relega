# `relega-device`

Portable `#![no_std]` + `alloc` device persistence and Sans-I/O MQTT 5.0 `QoS` 1 session engine ([`AC-MSG4.3`](../../docs/roadmap/messaging.md#profiles), [`AC-FLASH`](../../docs/roadmap/esp32.md#flash), [`H5`](../../docs/roadmap/esp32.md#h5)).

## Modules

- [`flash`](src/flash.rs): Two-slot alternating CRC32-checksummed [`FlashStore`](src/flash.rs) (`RLFL`) with write-to-inactive + read-back CRC verification, torn-write recovery, write-budget enforcement, fail-closed `UnsupportedSchema` and `UnrecoverableCorruption` handling, and [`MemoryFlash`](src/flash.rs) power-cut fault injection.
- [`mqtt5`](src/mqtt5.rs): Strict Sans-I/O MQTT 5.0 wire codec (`CONNECT`, `CONNACK`, `PUBLISH`, `PUBACK`, `DISCONNECT` with pre-allocation remaining-length checks), [`TopicAcl`](src/mqtt5.rs), [`MqttDeviceClient`](src/mqtt5.rs) (validates CBOR + MQTT bounds before flash admission, separates broker `PUBACK` from application `WireFrame::Ack`, supports edge-owner `last_command` persistence and retired-receipt reconciliation), and [`MqttGatewayReceiver`](src/mqtt5.rs) (enforces `TopicAcl` including `response_topic`, preserves `Operation` semantics, tracks in-flight acks organically, and enforces `MSG2`/`MSG3` capability guards).

## Verification & Cross-Compilation

```sh
cargo test --locked -p relega-device
cargo build --locked --release -p relega-device --target riscv32imc-unknown-none-elf
cargo build --locked --release -p relega-device --target riscv32imac-unknown-none-elf
```

> **Evidence scope:** Protocol behavior, power-cycle recovery, and cross-builds are host-certified; physical on-board [`H5`](../../docs/roadmap/esp32.md#h5) certification on ESP32 hardware remains tracked separately.
