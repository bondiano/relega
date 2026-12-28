# Relega on ESP32 with `no_std` and `alloc`

**Status — accepted and implemented for library builds.** [Build commands](../../../esp32.md#builds) · [Embedded & ESP32 Guide](../../../esp32.md)

## Problem

A bot author wants to test a `/status` command on a workstation and run the same handler on ESP32, ESP32-C3, and ESP32-C6. Firmware brings its own network stack and async execution model. On C3 there is no `Arc`, which the router uses to pass a handler to the matched route. How do we keep one bot API and one Telegram model across all three chips?

## Decision

**Firmware with custom events uses `relega-core` with `default-features = false`.** The [device example](../../../../examples/room/examples/device.rs) holds the same actor and plugin as the WebSocket server. The board supplies decoded input and a bounded reply queue. The [sensor path](../../../../examples/room/README.md) uses a fixed-size entity with one unconfirmed fact. Compiling the cluster library checks portability of the protocol. A live voter also needs a storage budget, log compaction and a network driver.

**Telegram firmware depends on the public `relega` facade with `default-features = false`.** For ESP32, the [models](../../../../crates/telegram-types/src/lib.rs), [client](../../../../crates/telegram-client/src/lib.rs), [core](../../../../crates/core/src/lib.rs), and [facade](../../../../src/lib.rs) all build using `core` and `alloc`. The [code generator](../../../../xtask/src/codegen.rs) emits platform-independent types and requests. The `#[derive(Scene)]` procedural macro runs on the build host.

| Layer | Provides |
| --- | --- |
| Relega | Request encoding, response decoding, `Bot`, `Router`, scenes, and state for a single `ChatActor` |
| Firmware | Global allocator, networking, TLS, token, transport, and update polling loop. An async bot also needs an executor |
| Tokio application | [reqwest and Tokio adapters](../../../architecture.md#http-and-runtime) enabled via feature flags. The default facade build still enables `reqwest` |

The [example](../../../../examples/esp32.rs) accepts `Execute<SendMessage>`. Passing `Client<T>` requires `T: Transport + Sync` with `Send` futures. For standalone requests without an executor, [`SyncTransport` and `execute_sync`](../../../../crates/telegram-client/src/independent.rs) are available.

### Handler ownership

The [router](../../../../crates/core/src/router.rs) chooses its storage strategy based on `target_has_atomic = "ptr"`. When atomic pointer operations are available, the [matched route](../../../../crates/core/src/router/plan.rs) receives a cloned `Arc`. On ESP32-C3, it receives a clone of the function or closure itself. Consequently, handlers, middleware, access checks, and rejection handlers require `Clone` on C3, while `Send` and `Sync` bounds remain unchanged. Unmatched routes clone nothing.

## Alternatives considered

**Target ESP-IDF with `std` only.** Couples the library build to one firmware environment and leaves applications using only `core` and `alloc` unsupported.

**Port only the client.** Forces the application to re-implement routing and verify command behavior separately on the board.

**Go allocator-free.** The shared model uses `String`, `Vec`, and `Box` for strings, lists, and recursive fields. Moving to fixed-capacity buffers requires bounding every such field and defining overflow behavior, and a separate ESP32 model would need updating and verification on every Bot API contract change.

**Replace `Arc` with `Rc` in the router.** Breaks `Send` and `Sync` compatibility for the shared program. Requiring `Clone` on every platform would also impact existing applications whose closures own non-`Clone` state.

## Consequences

The [command test](../../../../examples/esp32.rs) verifies the recipient and reply text on a host machine. A [dedicated CI job](../../../../.github/workflows/ci.yml) builds both the library and the example in release mode for ESP32, ESP32-C3, and ESP32-C6. Both artifacts are `rlib`s. Firmware image linking, booting, and live Telegram execution belong to [physical board verification](../../../esp32.md#5-evidence-boundary-host-vs-physical-hardware).

On `target_os = "none"` targets, [core](../../../../crates/core/Cargo.toml) omits `tracing`. An unknown entry in `allowed_updates` still returns `UnknownUpdateKind`. Diagnostic output is the firmware's responsibility.

The shared model costs heap allocation. The transport returns the complete response body in a `Vec<u8>`, and the client allocates typed values during decoding. `GetUpdates::new().limit(1)` caps the update count, but a single response's size still depends on its payload. On C3, cloning captured handler state adds to memory usage. In the example, the closure holds only a client reference and a chat ID.

This decision covers library portability. The [deployment roles](../../../esp32.md#roles) place state ownership on the board or server. The device example loses its receipt and pending fact on reset. [Flash recovery](../../../esp32.md#flash) and MQTT delivery are host-verified in [`relega-device`](../../../../crates/device/README.md) and require separate physical board tests before claiming hardware persistence guarantees.
