# One room on a device, in a browser and in a cluster simulation

[Project](../../README.md) · [WebSocket demo](../webchat/README.md) · [Domain roadmap](../../docs/roadmap/domains.md) · [ESP32 setup](../../README.md#building-for-esp32)

The [room library](src/lib.rs) uses `no_std` with `alloc`. Its only normal dependency is `relega-core` with default features disabled. There are two independent ways to use it.

* **Conversation.** `RoomBot` handles a complete text frame. It combines the [registration scene](../shared/profile.rs) with a per-conversation `/visit` command. The WebSocket service and the [device example](examples/device.rs) use exactly this plugin. The [Telegram scenario](../../tests/scenes.rs) reuses the registration scene through `text_scene_with`.
* **Counter.** `Room::decide(&Visit(count))` checks group size and overflow. `Room::evolve(&Visited { total })` applies a fact. A sensor can use this fixed-size model without constructing strings or running an async executor.

The text path calls the room's decision directly. Every `/visit` is a new arrival, even after a lost reply. The sensor path uses [`Entity::submit`](../../crates/core/src/domain.rs) to distinguish a retry from a new arrival. The two paths have independent state.

## Firmware integration

The commands below build the library and the [device adapter](examples/device.rs) as release `rlib` artifacts. Install the [toolchain for your board](../../README.md#building-for-esp32) first.

| Chip | Target | Build |
| --- | --- | --- |
| ESP32-C3 | `riscv32imc-unknown-none-elf` | `cargo room-c3` |
| ESP32-C6 | `riscv32imac-unknown-none-elf` | `cargo room-c6` |
| ESP32 | `xtensa-esp32-none-elf` | `cargo +esp room-esp32` |

For text, allocate one `Actor<Session, Frame>` per active room. Pass each complete UTF-8 input to `on_text` and await the result before the next turn. Set `Frame::send` to a nonblocking enqueue function. If the queue is full, return the reply as an error so the actor retains the previous state. Keep the actor across reconnects. Bound input length and the number of active sessions to the device's memory budget.

Firmware supplies the allocator, executor, frame decoder and output queue. For a WebSocket connection it also supplies the network stack, handshake, fragmentation handling and any TLS. A UART line works as a local input. The builds do not link or flash a firmware image.

For a sensor, keep one `Entity<i64, Room>` per address. Call `on_arrival` with a strictly increasing command ID from one writer. Retry the same ID and count after an uncertain result. Publish the fact returned by `pending()`, and call `acknowledge(&address, command_id)` only when the receiver confirms that fact. One unconfirmed fact blocks further changes. The host retains only the latest receipt, including a rejection. A reset loses the state, receipt and pending fact.

For example, submit ID 42 with count 3 twice. The total stays at 3 and the original fact remains pending. Submitting ID 45 with count 2 returns `Pending`. Acknowledge 42 and retry 45 to reach 5. A late acknowledgment for 42 cannot retire 45. See the [ESP32 roles](../../docs/roadmap/esp32.md#roles) for ownership choices, [`relega-device`](../../crates/device/README.md) for the host-verified `#![no_std]` `FlashStore` + MQTT 5 engine, and [flash tests](../../docs/roadmap/esp32.md#flash) for the remaining physical board power-cut runs.

## Check the same decision on two hosts

Run `cargo test --locked -p relega-room`. The [local tests](tests/portable.rs) check retries, rejections, stale acknowledgments and capacity. The [replication test](tests/replication.rs) runs two visits through a local entity and a three-voter `Network::for_entities`. A worker reads the input and snapshot after `Begin`. `Finish` records the resulting snapshot and pending fact together. The test transfers ownership before delivery, rejects a late acknowledgment and reboots a replica. The final count is five on every host and the acknowledged facts stay retired.

The simulator runs on the development machine; explicit log compaction (`Event::Compact`) and receipt pruning (`Command::PruneReceipts`) are implemented in `relega-cluster`, and live multi-process TCP+mTLS execution with `DM4` external delivery lives in [`relega-cluster-net`](../../crates/cluster-net/src/lib.rs). Tune explicit pruning and memory budgets before running a voter on a constrained board.
