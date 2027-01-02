# Portable Room Model (Device, WebSocket, and Cluster Simulation)

[Project](../../README.md) · [Examples](../README.md) · [WebSocket Demo](../webchat/README.md) · [Cluster](https://bondiano.github.io/relega/docs/cluster/) · [ESP32 Guide](https://bondiano.github.io/relega/docs/esp32/)

The [room library](src/lib.rs) is `#![no_std]` with `alloc`. Its only normal dependency is `relega-core` with default features disabled. It provides three portable domain building blocks reused across embedded devices, WebSocket servers, and replicated clusters:

- **Conversation (`RoomBot`, `Session` in `src/lib.rs`):** Handles a complete UTF-8 text frame by combining the shared [registration scene](../shared/profile.rs) with a per-conversation `/visit` command. Both [`examples/webchat`](../webchat/README.md) and the [device adapter](examples/device.rs) run this exact plugin; the [Telegram scenario](../../tests/scenes.rs) reuses the registration scene via `text_scene_with`.
- **Fixed-size visitor counter (`Room` in `src/lib.rs`):** Pure `Aggregate` where `Room::decide(&Visit(count))` rejects empty groups and `u32` overflow, and `Room::evolve(&Visited { total })` applies the committed fact. A sensor can run this model without allocating strings or starting an async executor.
- **Multi-member room and isolated private dialog (`GroupRoom`, `PrivateDialog`, `react_as_bot` in `src/group.rs`):** Pure `#![no_std]` room state with owner-managed membership, monotonic sequence numbers, bounded history ring buffer, loop-proof bot participant reactions, and a separate per-user private dialog — reused by [`examples/webrooms`](../webrooms/README.md).

The text path calls `Room::decide` directly: every `/visit` counts a new arrival even if a previous reply was dropped. The sensor path wraps `Room` in [`Entity`](../../crates/core/src/domain.rs) to distinguish retries from new arrivals via explicit command IDs. The two paths keep independent state.

## Firmware Integration (ESP32)

The commands below cross-compile the library and [device adapter](examples/device.rs) as release `rlib` artifacts. Install the board toolchain first (see [ESP32 builds](https://bondiano.github.io/relega/docs/esp32/#builds)).

| Chip | Target | Build |
| --- | --- | --- |
| ESP32-C3 | `riscv32imc-unknown-none-elf` | `cargo room-c3` |
| ESP32-C6 | `riscv32imac-unknown-none-elf` | `cargo room-c6` |
| ESP32 | `xtensa-esp32-none-elf` | `cargo +esp room-esp32` |

- **Text mode:** Allocate one `Actor<Session, Frame>` per active room. Pass each complete UTF-8 input to `on_text` and await the turn before starting the next. Implement `Frame::send` as a nonblocking enqueue that returns the reply as `Err` when the queue is full so the actor retains its prior state. Keep the actor across reconnects and bound input length and session count to the board's RAM budget. Firmware supplies the allocator, executor, frame decoder, output queue, and any transport (UART or WebSocket/TLS). These builds produce `rlib` libraries and do not link or flash firmware images.
- **Sensor mode:** Keep one `Entity<i64, Room>` per address. Call `on_arrival` with a strictly increasing `command_id` from a single writer. Retry the same `(command_id, count)` after an uncertain send. Publish the fact returned by `pending()`, and call `acknowledge(&address, command_id)` only once the receiver confirms that fact.

## Guarantees and Failure Boundaries

- **Single unconfirmed fact gate (`tests/portable.rs`):** Submitting ID `42` with count `3` twice keeps `total = 3` and leaves the original pending fact intact. Submitting ID `42` with a different count returns `SubmitError::Conflict`. Submitting ID `45` while `42` is unacknowledged returns `SubmitError::Pending`. After acknowledging `42`, retrying `45` advances the total to `5`, and a late acknowledgment for `42` cannot retire `45`. Rejected commands retain their receipt without emitting a pending fact.
- **Volatile RAM boundary on `Entity`:** An in-memory `Entity` loses state, receipts, and pending facts on power reset. See [ESP32 ownership roles](https://bondiano.github.io/relega/docs/esp32/#roles), [`relega-device`](../../crates/device/README.md) for the host-verified `#![no_std]` `FlashStore` + MQTT 5 engine, and [flash persistence](https://bondiano.github.io/relega/docs/esp32/#flash) for the host-vs-hardware evidence boundary.
- **CBOR wire compatibility (`tests/cbor_device.rs`):** Verifies the shared golden CBOR wire fixtures decode on the device side and apply cleanly into `Entity<i64, Room>`.
- **Multi-host replication parity (`tests/replication.rs`):** Runs identical visits through a local `Entity` and a three-voter `Network::for_entities` cluster simulation (`Begin` -> pure `decide`/`evolve` -> `Finish`). Verifies planned ownership handoff before delivery, rejection of stale owner acknowledgments, duplicate retry convergence, and voter crash/restart recovery to the same total (`5`) with zero orphaned outbox entries. Live multi-process TCP+mTLS execution with external delivery lives in [`relega-cluster-net`](../../crates/cluster-net/src/lib.rs); tune explicit log compaction (`Event::Compact`) and receipt pruning (`Command::PruneReceipts`) before placing a voter on a constrained board.

## Run and Test

```sh
# All portable, group, reservation, CBOR fixture, cluster simulation, and seeded failure tests
cargo test --locked -p relega-room

# Three-level architecture course (SupportCase + RoomReservation: maps, CI boundaries, contracts, seeded sim)
cargo test --locked -p relega-room --test seeded_failure_sim -- --nocapture
cargo test --locked -p relega-testing --test three_level_course_and_atlas

# Cluster replication parity test only
cargo test --locked -p relega-room --test replication

# Device CBOR fixture test only
cargo test --locked -p relega-room --test cbor_device
```

## Three-Level Architecture Course (`X12`)

`relega-room` (`RoomReservation`) serves as the chat-free companion application to 4-channel `SupportCase` across all three architectural levels (Level 1 pure domain & projections, Level 2 DOT/Mermaid maps + CI boundary/topology/contract checks, Level 3 durable booking saga + `SeededAppSimulator` failure testing) with **zero messaging SDK dependencies**. See [docs/architecture/three-level-architecture-course.md](../../docs/architecture/three-level-architecture-course.md).
