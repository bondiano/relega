# Standalone Client and Three Execution Modes

**Status — accepted and implemented.** [All decisions](../../README.md) · [Request contract](bot-api.md) · [Built-in transports](http-transports.md)

## Problem

A single Telegram API call is needed by a server bot, a synchronous CLI tool, and a device running its own executor. In a plugin test, mocking `sendMessage` alone is often enough. Requiring every consumer to adopt one HTTP stack or implement the entire Bot API is costly and awkward.

## Decision

[`relega-telegram-client`](../../../../crates/telegram-client/src/lib.rs) depends on `relega-telegram-types` independently of `relega-core`. The core only pulls in these models through its `telegram` feature. With default features disabled the client works on `core` and `alloc`. The [optional middleware, queue and broadcast](../../../../crates/telegram-client/README.md#outbound) require `std`. A plain `Client<T>` call does not start a runtime, spawn background tasks, or retry on its own. The transport owns connections and credentials.

| Consumer | Interface | Call |
| --- | --- | --- |
| Plugin shared across tasks | `Transport: Sync` and `Execute<R>` with `impl Future + Send` | `api.execute(GetMe::new()).await?` |
| Synchronous code | `SyncTransport` | `api.execute_sync(GetMe::new())?` |
| Local executor | `LocalTransport` with no `Send` or `Sync` bounds on transport or future | `api.execute_local(GetMe::new()).await?` |

All three paths share the same `prepare` and `decode` logic. Parameter validation, nested `attach://` references, JSON serialization, success result types, and error classification are identical. If a transport does not support file uploads, the call fails with `MultipartUnsupported` before sending. [Tests using `Rc`](../../../../crates/telegram-client/tests/independent.rs) exercise the local and synchronous modes without a thread pool.

At a plugin boundary, `A: Execute<SendMessage>` lets tests stub a single method. `Client<Mock>` covers real serialization. Local and synchronous calls live on `Client<T>`; they do not automatically implement the async `Execute<R>` used by actors.

## Alternatives considered

**One mandatory Tokio dependency for the entire library.** Simplifies picking a networking stack, but ties the models, client, and testing to a specific OS and scheduler. The actor executor is attached [separately](session-actors.md).

**One trait covering the entire Bot API.** [Frankenstein 0.54.0](https://docs.rs/frankenstein/0.54.0/frankenstein/) provides separate `trait-sync` and `trait-async` with built-in ureq and reqwest adapters, which is a useful reference for transport independence. Relega expresses a plugin's requirement via a single `Execute<R>` and determines the result via `R::Output`, so a simple mock needs only one implementation.

**A single async interface using `async-trait` or `BoxFuture`.** Convenient for heterogeneous client collections at runtime, but adds future type erasure on the hot path. [Frankenstein's approach](https://github.com/ayrat555/frankenstein/blob/c9453393148606e022346fa789064978a9ad5bac/src/trait_async.rs#L79-L87) drops `Send` on WASM; Relega makes local transports available on native targets as well.

**A shared `Runtime` trait.** Executing a request does not need generic `spawn`, timers, channels, or cancellation. Each concrete executor defines those rules where it owns tasks. In [firmware](esp32.md), the application supplies both the executor and the transport.

## Consequences

Users pick the execution mode through the transport type, and the compiler infers the response type. All three short call paths must be tested against the same suite of scenarios. A blocking client occupies its thread for the full round trip. Local code using `Rc` needs a custom transport. Compiling for WASM does not by itself provide a ready-made browser HTTP client.
