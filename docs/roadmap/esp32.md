# Relega on ESP32

[Roadmap](../roadmap.md) · [Portability Decision](../decisions/accepted/architecture/esp32.md) · [Setup & Build](../../README.md#building-for-esp32)

Run the [same room](domains.md#dm2) on a device and on a WebSocket host. A device can supply text frames to the registration bot or send counted arrivals directly to a room entity. The [Telegram status example](../../examples/esp32.rs) remains a separate consumer. Both paths need firmware and board-specific I/O before hardware verification.

<a id="roles"></a>

## Who owns the decision?

Choose one owner for each address before selecting the [transport](../messaging.md#transports). The current [room example](../../examples/room/README.md) runs locally in RAM. The following deployment choices describe where to put it as firmware support lands.

| Role | While disconnected | On reconnect |
| --- | --- | --- |
| Standalone | The board owns the room. A local sensor or UART can still submit commands within the board's capacity | No network is required. Recovery after reset needs a [device store](#flash) |
| Edge | The board owns a local count and records a fact for a remote projection. A full outbox blocks additional visits | Resend pending facts with their original IDs. The server deduplicates them and acknowledges each applied fact |
| Remote | The server owns the room. The board may queue a bounded request and show it as pending | Retry the same command and obtain the server's receipt before reporting a committed visit |

Edge and Remote can coexist for different addresses. Avoid two independent writers to the same counter during a partition. None of these roles requires the device to vote in a cluster.

<a id="h0"></a>

## H0. Host tests and cross-compilation

**Implemented for the host and RISC-V builds · prereq [A1](agents.md#a1).** `relega-room` uses `no_std` with `alloc`. Its [device example](../../examples/room/examples/device.rs) supplies the application boundary for a decoded text frame and a nonblocking reply queue. It also exposes a sensor input for a group of arrivals. The [build aliases](../../.cargo/config.toml) compile libraries. Firmware startup, an allocator for the text path, drivers, and flashing belong to the board project.

```sh
cargo relega test agents
cargo test --locked -p relega --no-default-features --example esp32
rustup target add riscv32imc-unknown-none-elf riscv32imac-unknown-none-elf
cargo room-c3
cargo room-c6
```

| Board | Target | Room and device example | Telegram status bot |
| --- | --- | --- | --- |
| ESP32-C3 | `riscv32imc-unknown-none-elf` | `cargo room-c3` | `cargo esp32c3` |
| ESP32-C6 | `riscv32imac-unknown-none-elf` | `cargo room-c6` | `cargo esp32c6` |
| Classic ESP32 · [Xtensa CI](../../.github/workflows/ci.yml) | `xtensa-esp32-none-elf` | `cargo +esp room-esp32` | `cargo +esp esp32` |

For the room library alone, run `cargo build --locked -p relega-room --target riscv32imc-unknown-none-elf --release` for C3 or substitute `riscv32imac-unknown-none-elf` for C6. The [Xtensa toolchain](../../README.md#building-for-esp32) has a separate CI check. Cross-compilation leaves execution on each physical chip unverified.

[CI](../../.github/workflows/ci.yml) also cross-builds `relega-cluster`, `relega-core --no-default-features --features cbor`, `relega-device` (`FlashStore` + MQTT 5 QoS 1), and `relega-room --features cbor` for ESP32-C3, ESP32-C6, and Classic ESP32 (Xtensa). A successful build establishes target compatibility, not on-board execution or power-loss recovery. Running even one voter requires a measured memory budget and active log compaction.

```sh
cargo build --locked --release -p relega-cluster --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
cargo build --locked --release -p relega-core --no-default-features --features cbor --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
cargo build --locked --release -p relega-device --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
cargo +esp build --locked --release -p relega-cluster --target xtensa-esp32-none-elf -Zbuild-std=core,alloc
cargo +esp build --locked --release -p relega-device --target xtensa-esp32-none-elf -Zbuild-std=core,alloc
```

<a id="h1"></a>

## H1. On-Board Execution Without Network

**Planned · prereq [H0](#h0).** Start with one available board and record the board model, RAM, PSRAM, toolchain, build and flash commands. Compare each result with the host tests after a cold boot.

1. Pass `/name`, a name, `/visit` and `yes` to `on_text`. Saturate the reply queue on one turn. Check that the failed enqueue keeps the previous step, then retry with capacity available.
2. Submit `on_arrival` twice with command ID 42 and count 3. Verify a single pending fact and a total of 3. Acknowledge it, then submit ID 45 with count 2. Compare the total of 5 with the [simulated handoff](../../examples/room/tests/replication.rs).
3. Feed recorded updates to the Telegram `status_bot` with a test transport. Only `/status` from the configured chat sends `ESP32 online`. Repeat without Wi-Fi or a token.
4. Record binary size, stack usage and peak heap for each path. Board results apply only to the tested hardware.

<a id="h2"></a>

## H2. HTTPS for Bot API Requests

**Planned · prereq [H0](#h0).** In parallel with H1, test a [`Transport::post_json`](../../crates/client/src/lib.rs) implementation for the chosen board on a testbed. First check whether the transport is `Sync` and its returned future is `Send`. If the networking stack only supports local futures, test communication through a bounded queue backed by a single networking task. For the first milestone, an adapter inside the firmware project is enough.

**AC**

1. Against the testbed, `getMe` parses a success response. Telegram errors with `retry_after`, dropped connections, and invalid certificates are distinct. The test token never appears in logs or error text. Reuse the [C2 scenarios](client.md#c2).
2. Set a byte cap on the response body. Test a body at the exact limit and one byte over, including without `Content-Length`. Exceeding the cap stops reading, returns an error, and releases the buffer; the next request succeeds.
3. After [H1](#h1), execute `getMe` from the board over Wi-Fi and HTTPS. Compare peak memory during connection setup and response parsing against offline measurements.

<a id="h3"></a>

## H3. Telegram Command and Connection Recovery

**Planned · prereq [H1](#h1) and [H2](#h2).** Provision a dedicated test bot. Only the board polls it via `GetUpdates::new().limit(1)`, feeds each update into `dispatch`, and replies via `SendMessage`. Follow [C5 rules](client.md#c5) for errors and retries.

**AC**

1. The allowed chat receives one `ESP32 online` reply. Other commands and foreign chats receive no reply. After handling or skipping an update, the next request sends `offset = update_id + 1`.
2. If Wi-Fi drops mid-poll, retry `getUpdates` with the same offset. Once connectivity returns, a new command gets a reply without rebooting the board.
3. On the testbed, accept `sendMessage` and drop the connection before replying. Record the indeterminate outcome, verify send count, and replay the same `update_id` within one boot: no second send occurs. Guarantees across power loss require a separate state-persistence decision.
4. Publish reproduction commands and memory measurements for each tested board. Results from one board do not carry over to others; until run individually, only [H0](#h0) is confirmed for them.

<a id="h4"></a>

## H4. Device WebSocket client and power-loss recovery

**Partial (host two-slot `FlashStore` verified in [`crates/device/src/flash.rs`](../../crates/device/src/flash.rs) and cross-built for ESP32-C3/C6/Xtensa; physical board WebSocket SDK adapter and hardware power-cut tests open) · prereq [H1](#h1).** The browser example already has a server. A board still needs an SDK adapter for the socket handshake, framing, reconnects and bounded I/O. Exercise the following separately from the Telegram polling path.

1. Connect the device to a test server. Decode complete text frames, including a fragmented one, and reject oversized input before it reaches `on_text`. Test a slow writer without growing a queue indefinitely.
2. Disconnect the network during confirmation. Keep the actor alive, reconnect, and finish the same form. Check that a connection change does not add a visit.
3. Exercise the [device store](#flash) with the sensor path independently of socket lifetime. With [MSG4](messaging.md#msg4), disconnect after the server commits a remote command and before the device sees the result. Resume with the same ID using the [A4 protocol](agents.md#a4). The live text demo has no replay protocol.

<a id="flash"></a>

### Bounded flash recovery

**Partial (`FlashStore` implemented and host-tested in [`crates/device/src/flash.rs`](../../crates/device/src/flash.rs) and [`mqtt5_and_cross_version.rs`](../../crates/device/tests/mqtt5_and_cross_version.rs); physical board power-cut runs open for H4 and H5).** Start with one address, one producer and one outstanding fact as in the [sensor example](../../examples/room/examples/device.rs). Add a durable host around the pure decision. The RAM-only `Entity` has no restore operation.

1. Limit the encoded record size, available flash pages and write rate. Store the schema version, generation, address, producer identity and ID high-water mark, aggregate state, latest command and outcome (including refusal), and any pending output with its stable ID. A remote producer persists its ID and request together before sending. Never reuse an ID on reboot or wraparound.
2. Write a complete checksummed generation to the inactive slot and verify it before acknowledging a local commit. Keep the prior valid slot intact while writing its replacement. Alternate slots only after a successful durable write. On ESP-IDF, use a bounded blob per slot and explicit [NVS commit](https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/storage/nvs_flash.html). Avoid assumptions about atomic updates across keys. Bare-metal firmware supplies its own flash driver and erase layout.
3. Recover the newest complete generation. Distinguish an interrupted write from a newer incompatible schema. Stop on unsupported versions or unrecoverable corruption. Never silently initialize an already provisioned counter. Persist retirement of the pending output only after its matching application acknowledgment.
4. Cut power before, during and after each write, including retirement. Retry the original visit and verify one increment, a stable receipt and no missing unacknowledged fact. Inject a full partition, a torn record and an expired ID. Report peak bytes, writes and erases per visit, recovery time and observed behavior on each tested board.

<a id="h5"></a>

## H5. MQTT 5 and recovery after disconnection

**Partial (`#![no_std]` Sans-I/O MQTT 5 QoS 1 engine and `FlashStore` implemented and host-verified in [`crates/device/src/mqtt5.rs`](../../crates/device/src/mqtt5.rs) and [`mqtt5_and_cross_version.rs`](../../crates/device/tests/mqtt5_and_cross_version.rs), cross-built for ESP32-C3/C6/Xtensa; physical hardware run open) · requires [H1](#h1), [bounded flash recovery](#flash) and the [MSG4 format and fixtures](messaging.md#msg4).** The hardware run certifies the [MQTT transport profile](messaging.md#profiles) on real silicon. Test an Edge publisher and a Remote command producer against a broker and an application receiver. Keep MQTT and the board SDK outside the core.

1. Bind authenticated devices to allowed addresses and topics. Bound packet bytes, in-flight messages and offline storage. Reject excess commands before admission. Reserve QoS 0 for disposable signals such as current temperature.
2. Use [MQTT 5 QoS 1](https://docs.oasis-open.org/mqtt/mqtt/v5.0/os/mqtt-v5.0-os.html) for retryable commands and facts. A successful publisher `PUBACK` confirms the broker hop. Retain the output until a matching [application acknowledgment](../messaging.md#acknowledgments) confirms the receiver's commit. Carry the original application ID across new MQTT packet IDs and connections.
3. Disconnect after `PUBACK` while the receiver is offline. Expire the broker session and the [ESP-MQTT outbox](https://docs.espressif.com/projects/esp-mqtt/en/latest/esp32/), reboot, then recover from flash. Drop the application acknowledgment after commit and repeat. Both cases must converge to one applied visit within the receiver's deduplication window.
4. Reject a changed payload under the same ID. Ignore stale or foreign acknowledgments. After the receiver has retired a receipt, require reconciliation before issuing a replacement command. Include broker traces, receiver state and board measurements in [T2](testing.md#t2).
