---
title: "Embedded and ESP32 Guide"
description: "Build and test portable actors, Telegram bots, flash storage, and MQTT 5 on ESP32, ESP32-C3, and ESP32-C6."
sidebar:
  label: "Embedded & ESP32"
---

`relega-core`, `relega-cluster`, `relega-device`, `relega-room` and the minimal Telegram facade (`relega` with `default-features = false, features = ["telegram"]`) support `#![no_std]` and `alloc` without Tokio or desktop HTTP clients.

<a id="roles"></a>

## 1. Ownership roles for embedded devices

![ESP32 Standalone, Edge, and Remote ownership roles over two-slot CRC32 FlashStore, canonical CBOR, and MQTT 5](/relega/diagrams/d2/17-esp32-roles-flash.svg)

Choose a single authority for each entity address before picking a transport. Avoid two independent writers mutating the same counter during a disconnect. None of these roles requires a microcontroller to vote in a cluster.

| Role | While disconnected | On reconnect |
| --- | --- | --- |
| **Standalone** | The board owns the entity and processes local sensor or UART commands within bounded memory | No server required; power-loss recovery uses bounded local flash (`FlashStore`) |
| **Edge** | The board owns local state and queues past-tense facts for a remote projection; a full outbox rejects new commands until acknowledged | Resend pending facts with their original command IDs; the server deduplicates and returns application acknowledgments |
| **Remote** | The server owns the entity; the board persists and queues a bounded pending command | Retry the same command ID and wait for the server's receipt before reporting commit |

Edge and Remote roles can coexist on the same board for different addresses (for example, the board owns local sensor readings while the server owns desired configuration).

## 2. Portable architecture and chip constraints

- **`no_std` + `alloc`:** firmware initializes a [global allocator](https://docs.espressif.com/projects/rust/book/application-development/alloc.html), configures networking, and provides an HTTPS or MQTT transport.
- **ESP32-C3 (no pointer atomics):** `riscv32imc-unknown-none-elf` lacks atomic CAS needed for `Arc`. Relega's router switches automatically on `target_has_atomic = "ptr"`, cloning matched handlers, middleware, and guards directly instead of wrapping them in `Arc`. Keep captured handler closures small and `Clone`.
- **Classic ESP32 (Xtensa):** keep `Arc` allocations in internal RAM due to [PSRAM atomic restrictions](https://docs.espressif.com/projects/rust/book/application-development/alloc.html#psram).
- **Bounded response buffers:** the Telegram client buffers each HTTP response body in a `Vec<u8>`. Start polling with `GetUpdates::new().limit(1)` and enforce an explicit response byte cap in the board's `Transport` implementation (including chunked responses without `Content-Length`).

<a id="flash"></a>

## 3. Bounded flash persistence and MQTT 5 (`relega-device`)

[`relega-device`](https://github.com/bondiano/relega/blob/main/crates/device/README.md) provides `#![no_std]` + `alloc` building blocks for power-loss recovery and gateway transport:

- **Two-slot CRC32 `FlashStore` (`RLFL`):** alternates writes into the inactive flash slot, computes and reads back CRC32 verification before advancing generations, preserves the prior valid slot if power cuts mid-write, enforces bounded write/size budgets, and fails closed on `UnsupportedSchema` or `UnrecoverableCorruption` rather than resetting a provisioned counter.
- **Canonical CBOR framing (`RLCB`, `relega-core` `cbor` feature):** deterministic wire encoding with strict integer range checks, pre-allocation size caps, and fail-closed rejection of unknown schema versions or mandatory fields.
- **Sans-I/O MQTT 5.0 QoS 1 engine (`MqttDeviceClient`, `MqttGatewayReceiver`):** validates CBOR and MQTT byte limits before flash admission, enforces `TopicAcl` (including `response_topic`), and strictly separates broker-hop `PUBACK` from end-to-end application acknowledgment (`WireFrame::Ack`). A device retains pending commands in flash across MQTT reconnects and broker session expiry until the matching application ack arrives.

<a id="builds"></a>

## 4. Host verification and cross-compilation

[CI](https://github.com/bondiano/relega/blob/main/.github/workflows/ci.yml) checks the RISC-V and Xtensa builds separately. The Cargo aliases are defined in [`.cargo/config.toml`](https://github.com/bondiano/relega/blob/main/.cargo/config.toml).

### Host tests (no hardware required)

```sh
cargo test --locked -p relega-device
cargo test --locked -p relega-room --features cbor-fixtures
cargo test --locked -p relega --no-default-features --features telegram --example esp32
cargo relega test agents
```

### ESP32-C3 and ESP32-C6 (RISC-V, uses `rust-toolchain.toml`)

```sh
rustup target add riscv32imc-unknown-none-elf riscv32imac-unknown-none-elf

cargo esp32c3
cargo esp32c6
cargo room-c3
cargo room-c6

cargo build --locked --release -p relega-cluster --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
cargo build --locked --release -p relega-core --no-default-features --features cbor --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
cargo build --locked --release -p relega-device --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
cargo build --locked --release -p relega-room --features cbor --lib --example device --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
```

### Classic ESP32 (Xtensa, requires `espup`)

```sh
cargo install espup --locked --version 0.19.0
espup install --targets esp32 --toolchain-version 1.100.0.0 --skip-version-parse
. "$HOME/export-esp.sh"

cargo +esp esp32
cargo +esp room-esp32
cargo +esp build --locked --release -p relega-core --no-default-features --features cbor --target xtensa-esp32-none-elf -Zbuild-std=core,alloc
cargo +esp build --locked --release -p relega-device --target xtensa-esp32-none-elf -Zbuild-std=core,alloc
```

Check `relega-cluster` separately. On Xtensa with toolchain `1.100.0.0`, LLVM can stop with `Cannot select` while optimizing this crate. In the [CI run](https://github.com/bondiano/relega/actions/runs/53174992970/job/164665462986), both examples above (`esp32` and `room-esp32`) built before this failure.

```sh
cargo +esp build --locked --release -p relega-cluster --target xtensa-esp32-none-elf -Zbuild-std=core,alloc
```

### Firmware dependency configuration

The paths below assume a sibling checkout of Relega 0.4.0 at `../relega`. For a Telegram bot on ESP32, enable the `telegram` feature.

```toml
[dependencies]
relega = { path = "../relega", default-features = false, features = ["telegram"] }
```

For a Telegram-free device with `RoomBot`, CBOR, `FlashStore`, and MQTT 5, use the room example and device crates.

```toml
[dependencies]
relega-core = { path = "../relega/crates/core", default-features = false, features = ["cbor"] }
relega-device = { path = "../relega/crates/device" }
relega-room = { path = "../relega/examples/room", features = ["cbor"] }
```

## 5. Evidence boundary: host vs. physical hardware

Host tests and CI cross-builds prove `#![no_std]` compilation, ABI compatibility, CBOR wire conformance, simulated flash power-cut recovery (`MemoryFlash`), and MQTT 5 state-machine behavior. They do **not** flash firmware or exercise physical NVS/SPI flash wear, Wi-Fi/TLS heap peaks, or physical brownout timing on silicon. Before claiming on-board persistence or networking guarantees for a specific board model, measure binary size, stack, peak heap, and physical power-cut recovery on that board directly.
