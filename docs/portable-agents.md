# Portable Stateful Agents (Without Telegram)

[Documentation Hub](README.md) · [Project README](../README.md) · [Architecture](architecture.md) · [Messaging & Recovery](messaging.md) · [Examples](../examples/README.md)

![Relega portable actors spanning servers, consensus clusters, and embedded ESP32 boards](assets/section-distributed.jpg)

Relega's core (`relega-core`) and keyed Tokio runtime (`relega-tokio`) have no Telegram, HTTP, or database dependencies when default features are disabled. You define your own event type `M`, state `S`, and actor key `K`, then connect whichever channel you need — WebSockets, Discord, Telegram, UART/MQTT on ESP32, or an internal event stream.

![Actor lifecycle, per-key FIFO mailbox admission, supervision, and graceful drain](diagrams/d2/02-actor-lifecycle-supervision.svg)

## 1. Run a local WebSocket agent

Start the anonymous WebSocket demo from the repository root with the [pinned Rust toolchain](../rust-toolchain.toml). No token or database is required:

```sh
cargo run --locked -p relega-webchat
```

Open `http://127.0.0.1:3000/` in your browser:

1. Send `/name`, enter `Anya`, and wait for confirmation. Click **Reconnect** and reply `yes`. Send `/name` again to see the saved name — the actor outlived the WebSocket connection.
2. Send `/visit` twice, reconnect, and send it once more. The count reaches `3`. **New chat** starts a separate room whose first visit counts as `1`.
3. Restart the server and reuse the conversation ID. The live actor is gone. This is the difference between reconnecting to a live in-memory actor and [recovering state across crashes](messaging.md#recovery).

The [Axum WebSocket server](../examples/webchat/src/main.rs) maps each incoming message's conversation ID to an `Address`, while each input carries its own reply channel:

```rust
let program = Bot::new(()).plugin(RoomBot);
let actors = Registry::keyed(program, Session::default, |input: &Input| {
    Some(Address {
        namespace: 1,
        id: input.session.clone(),
    })
})
.max_actors(256)
.start()?;
```

`relega-webchat` trusts client-supplied IDs and runs on loopback with a 30-minute idle timeout. For authenticated multi-user rooms with resumable cursors (`last_cursor` / `Gap`), optional SQLite WAL recovery, and live 3-voter cluster handoff, see [`examples/webrooms`](../examples/webrooms/README.md). See also the [WebChat reconnect and isolation tests](../examples/webchat/src/tests.rs).

## 2. Build with your own events

Add only the neutral crates with default features disabled (a direct in-process `Actor<S, M>` needs only `relega-core`):

```toml
[dependencies]
relega-core = { path = "../relega/crates/core", default-features = false }
relega-tokio = { path = "../relega/crates/tokio", default-features = false }
tokio = { version = "1", features = ["rt", "macros"] }
```

Three pieces compose any portable agent:

- **Define the behavior (`relega-core`):** `Actor<S, M>` processes one event at a time for state `S` and custom event `M`. The [counter test](../crates/core/tests/agents.rs) handles writes, rejections, and expiration with no network or runtime.
- **Choose a key (`relega-tokio`):** `Registry::keyed` maintains one task and one bounded FIFO mailbox per active key. The [stream test](../crates/tokio/tests/events.rs) groups events by stream ID and returns rejected inputs to the caller.
- **Connect any channel:** [`examples/shared/profile.rs`](../examples/shared/profile.rs) implements `Profile::step` once and runs unchanged across [WebChat](../examples/webchat/README.md), [WebRooms](../examples/webrooms/README.md), [Discord](../examples/discord/README.md), [Telegram](../tests/scenes.rs), and the [ESP32 device example](../examples/room/examples/device.rs). Each adapter chooses how to read inputs and deliver replies (see [channel adapters](architecture.md#channel-adapters)).

The root `relega` facade retains Telegram bindings even with `default-features = false` (for `no_std` Telegram bots). Depend directly on `relega-core` and `relega-tokio` (`default-features = false`) whenever you want zero Telegram types in your dependency graph.

## 3. Pure aggregates and testing an owner change

For state that must remain consistent across retries, disconnects, or worker handoffs, model mutations with [`Aggregate`](../crates/core/src/domain.rs) (`decide` produces a past-tense fact or typed refusal with zero I/O; `evolve` applies the fact deterministically).

The [room example](../examples/room/README.md) runs the same `Visit -> Visited` aggregate on a local `#![no_std]` device, inside WebChat, and inside the replicated cluster simulator:

```sh
cargo test --locked -p relega-room --test replication
```

The [replication test](../examples/room/tests/replication.rs) submits `Visit(3)`, hands ownership of the room to a second worker, and submits `Visit(2)`, retrying both commands and restarting a replica. The local counter and all three simulated replicas agree on five visitors.

The [portable sensor test](../examples/room/tests/portable.rs) exercises the local `Entity` retry contract:

- Re-submitting command `42` with the same payload returns `Duplicate`.
- Re-submitting command `42` with a different count returns `Conflict`.
- Submitting command `43` while command `42`'s fact awaits acknowledgment returns `Pending`.
- A RAM reset discards the local receipt; in a durable host or cluster, a successor resumes from persisted state and fences the previous owner's epoch.

For persistence, delivery guarantees, and multi-node execution, continue to [Messaging & Recovery](messaging.md), [Storage & Persistence](storage.md), [Distributed Clusters](cluster.md), or [Embedded & ESP32](esp32.md).
