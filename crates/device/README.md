# relega-device

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![no_std](https://img.shields.io/badge/no__std-alloc%20(ESP32)-0f766e)](https://github.com/bondiano/relega/blob/main/crates/device/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

`#![no_std]` + `alloc` two-slot CRC32 [`FlashStore`](https://github.com/bondiano/relega/blob/main/crates/device/src/flash.rs) and Sans-I/O MQTT 5.0 `QoS` 1 client/gateway engine ([`mqtt5`](https://github.com/bondiano/relega/blob/main/crates/device/src/mqtt5.rs)) for constrained microcontrollers (ESP32-C3, ESP32-C6, classic Xtensa ESP32) and host gateways.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/device.png" alt="relega-device — cosmic electrical relay fused onto a microcontroller chip with two glowing flash-memory crystal slots and radiating wireless waves" width="220" />
  <br />
  <sub><em><code>relega-device</code> — <code>#![no_std]</code> two-slot CRC32 flash recovery and Sans-I/O MQTT 5 for ESP32 devices.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-device">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#flashstore-rlfl">FlashStore</a> ·
  <a href="#sans-io-mqtt-50-engine">MQTT 5 engine</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a>
</p>

## Why relega-device?

IoT devices lose power mid-write, drop broker sessions mid-publish, and reboot with stale counters. Naive embedded stacks either corrupt flash on brownout, confuse MQTT broker `PUBACK` with end-to-end application commit, or allocate unbounded heap buffers from malicious broker frames.

`relega-device` makes constrained device messaging crash-safe and `#![no_std]`-clean:

- **Two-slot alternating CRC32 flash (`RLFL`).** Every commit writes `generation + 1` into the inactive slot (`A <-> B`) and verifies CRC32 + generation via read-back before flipping the active pointer — surviving torn writes and refusing silent counter resets if both slots are damaged.
- **Broker `PUBACK` strictly separated from application `WireFrame::Ack`.** Broker `PUBACK` acknowledges only the broker hop; pending commands stay in flash across broker session expiry and reboots until a matching terminal `WireFrame::Ack` (`Committed`/`Rejected`/`Delivered`) arrives, or `reconcile_pending` resolves `AckStatus::Unknown`.
- **Pre-allocation packet bounds & ACL anti-spoofing.** `inspect_packet_header` validates fixed-header flags, minimal varints, and `max_packet_bytes` before allocating a body; `MqttGatewayReceiver` enforces `TopicAcl` (rejecting wildcards and `..`), verifies `auth_client_id == acl.producer_id == env.source`, and refuses unconfigured durability claims fail-closed.
- **Zero OS, Wi-Fi, or Tokio dependencies.** Depends strictly on `relega-core` (`cbor`), cross-compiling cleanly for RISC-V and Xtensa ESP32 targets while running deterministic host fault tests.

Use `relega-device` for ESP32 firmware and host MQTT 5 gateways paired with [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) (`cbor`) aggregates; see [`examples/room`](https://github.com/bondiano/relega/blob/main/examples/room/README.md) and [`examples/esp32.rs`](https://github.com/bondiano/relega/blob/main/examples/esp32.rs).

## It provides

- **Bounded two-slot `FlashStore` (`RLFL`)** ([`src/flash.rs`](https://github.com/bondiano/relega/blob/main/crates/device/src/flash.rs)) — `FlashBackend` trait, `FlashSlot::{A, B}`, `FlashRecord`, `LastCommandRecord`, `PendingOutput`, `FlashStats`, `FlashError::{UnsupportedSchema, UnrecoverableCorruption, ...}`, optional `max_writes` wear budget, and deterministic `MemoryFlash` (`FlashFault::{TornWrite, PartitionFull}`)
- **Sans-I/O MQTT 5.0 `QoS` 1 codec & engines** ([`src/mqtt5.rs`](https://github.com/bondiano/relega/blob/main/crates/device/src/mqtt5.rs)) — `inspect_packet_header`, `encode_packet`, `decode_packet` (`CONNECT`, `CONNACK`, `PUBLISH` QoS 0/1, `PUBACK`, `DISCONNECT`; rejects QoS 2 and non-MQTT-5), `MqttLimits` (default `8 KiB` packet, `16` in-flight, `4 KiB` CBOR), `TopicAcl`, `MqttDeviceClient<B>`, `MqttGatewayReceiver<A>`, `DurableGatewaySink`, and `provision_device_flash`

## Quick start

```toml
[dependencies]
relega-device = { path = "../relega/crates/device" }
relega-core = { path = "../relega/crates/core", default-features = false, features = ["cbor"] }
```

```rust
use relega_core::cbor::WireOperation;
use relega_core::messaging::AdmissionLevel;
use relega_device::flash::{FlashStore, MemoryFlash};
use relega_device::mqtt5::{MqttDeviceClient, MqttLimits, provision_device_flash};

let mut store = FlashStore::recover(MemoryFlash::new(4096), /* max_schema_version */ 1, None)?;
provision_device_flash(&mut store, 1, address, "esp32-sensor-1", initial_state)?;
let mut client = MqttDeviceClient::new(
    store,
    MqttLimits::default(),
    "relega/room/cmd",
    "relega/room/ack",
    "relega/room/sig",
);

// Validates CBOR + MQTT byte caps BEFORE committing flash or advancing next_message_id:
let (_msg_id, _packet_id, publish_bytes) = client.queue_reliable_command(
    WireOperation::Tell { admission: AdmissionLevel::LocalDisk },
    "room.visit",
    1,
    payload,
    None,
)?;
// Broker PUBACK confirms only the broker hop; pending command stays in flash
// until `handle_incoming_ack` receives a matching application `WireFrame::Ack`.
```

## Architecture

Each device operates in `Standalone`, `Edge`, or `Remote` ownership mode over a two-slot `FlashStore`, framing canonical `RLCB` CBOR payloads inside bounded MQTT 5.0 packets.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/17-esp32-roles-flash.svg" alt="ESP32 Standalone/Edge/Remote roles over two-slot CRC32 FlashStore, canonical RLCB CBOR, and Sans-I/O MQTT 5 PUBACK vs WireFrame::Ack" width="520" />
  <br />
  <sub><em>ESP32 ownership roles, two-slot CRC32 flash persistence, and MQTT 5.0 ack separation (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/17-esp32-roles-flash.d2">D2 source</a>).</em></sub>
</p>

```text
Device Aggregate (Standalone / Edge / Remote)
└── MqttDeviceClient<FlashBackend>
    ├── FlashStore (RLFL 24B header + CRC32): Slot A <-> Slot B alternating writes
    │   └── Validates RLCB CBOR & MQTT packet limits BEFORE flash commit
    └── Sans-I/O MQTT 5.0 QoS 1
        ├── Broker PUBACK         -> broker hop only (pending command stays in flash)
        └── WireFrame::Ack (RLCB) -> end-to-end app commit (or Unknown -> reconcile_pending)
```

## `FlashStore` (`RLFL`)

- **Binary image:** 24-byte header (`magic = "RLFL"`, `fmt_ver = 1`, `schema_ver`, `gen`, `body_len`, `crc32`) + payload storing entity `Address`, `ProducerId`, monotonic `next_message_id`, aggregate `state_bytes`, latest `LastCommandRecord`, and at most one `PendingOutput`.
- **Atomic commit:** checks `max_schema_version`, optional `max_writes` wear budget, and `FlashBackend::slot_capacity`, writes `generation + 1` to the inactive slot, and reads back CRC32 + generation before flipping `active_slot`.
- **Fail-closed recovery:** cleanly distinguishes virgin flash (`0xFF`), a torn write in one slot (recovering the intact sibling), `FlashError::UnsupportedSchema` (newer format/schema), and `FlashError::UnrecoverableCorruption` (both slots damaged — never resets counters silently).

## Sans-I/O MQTT 5.0 engine

- **`MqttDeviceClient`:** validates inner `RLCB` CBOR and outer MQTT byte limits *before* flash admission so oversized commands never consume the pending slot or advance `next_message_id`. Redeliveries (`redeliver_pending`) rotate MQTT `packet_id` while preserving application `message_id`. Supports edge-owner incoming command deduplication (`apply_remote_command`) and zero-flash `QoS` 0 signals (`build_qos0_signal`). `AckStatus::Unknown` locks the pending slot (`ReconciliationRequired`) until `reconcile_pending`.
- **`MqttGatewayReceiver`:** validates incoming MQTT 5 packets and `TopicAcl` on both publish and `response_topic`, verifies `auth_client_id == acl.producer_id == env.source`, preserves `WireOperation` semantics (`Tell`/`Ask`/`Query`/`Signal`), deduplicates via `MessageHost`, tracks gateway-to-device `QoS` 1 acks against `max_in_flight`, and fails closed (`CapabilityRequired`) on `LocalDisk`/`Quorum` `Tell`, `Subscribe`, `Publish`, or `Schedule` unless backed by a `DurableGatewaySink` satisfying the requested admission level.

## Features & boundaries

- **Features:** none (`#![no_std]` + `alloc`).
- **Dependencies (`cargo relega graph`):** depends strictly on `relega-core` (`cbor` feature) at runtime; zero Telegram, HTTP, Tokio, or database dependencies.
- **Evidence boundary (host vs. physical hardware):** Host tests and CI cross-builds verify `#![no_std]` compilation, ABI compatibility, strict MQTT 5 / CBOR wire conformance, simulated `MemoryFlash` power-cut recovery, and `PUBACK` vs. application-ack separation. They do **not** run on physical ESP32 silicon or exercise real SPI/NVS flash wear, Wi-Fi/TLS peak heap, or hardware brownout timing; measure binary size, stack/heap headroom, and physical power-loss recovery directly on target hardware.

## Verification

```sh
cargo test --locked -p relega-device
cargo build --locked --release -p relega-device --target riscv32imc-unknown-none-elf
cargo build --locked --release -p relega-device --target riscv32imac-unknown-none-elf
```

See [ESP32 builds](https://github.com/bondiano/relega/blob/main/docs/esp32.md#builds) for classic Xtensa ESP32 (`xtensa-esp32-none-elf`) cross-compilation. Key test suite: [MQTT 5, power-cut flash & cross-version CBOR matrix](https://github.com/bondiano/relega/blob/main/crates/device/tests/mqtt5_and_cross_version.rs).

## Related crates & docs

- [Embedded & ESP32 Guide](https://github.com/bondiano/relega/blob/main/docs/esp32.md) · [Messaging & Recovery](https://github.com/bondiano/relega/blob/main/docs/messaging.md) · [Portable Room Example](https://github.com/bondiano/relega/blob/main/examples/room/README.md) · [ESP32 Bot Example](https://github.com/bondiano/relega/blob/main/examples/esp32.rs)
- Sibling crates: [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) · [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
