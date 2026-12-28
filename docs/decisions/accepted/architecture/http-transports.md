# Built-in HTTP Adapters for reqwest and ureq

**Status — accepted and implemented.** [All decisions](../../README.md) · [Standalone client](client.md) · [Shared HTTP rules](../../../../crates/telegram-http/README.md)

## Problem

A typical bot needs a network client with connection pooling. A one-shot CLI utility only needs a synchronous `main`. In both cases the request URL contains the bot token, a dropped connection leaves the outcome of a write unknown, and a short timeout can abort a healthy `getUpdates` call.

## Decision

The facade selects adapters through independent feature flags. Direct dependencies on `relega-telegram-reqwest` and `relega-telegram-ureq` allow using them without the bot core.

| `relega` build | Client constructor | Execution |
| --- | --- | --- |
| Default features | `telegram(token)?` | `Client<ReqwestTransport>` on the application's Tokio runtime |
| `default-features = false, features = ["ureq"]` | `telegram_sync(token)?` | `Client<UreqTransport>` on the calling thread, without Tokio |
| Default features plus `ureq` | Both functions available together | Chosen at each call site |
| `default-features = false, features = ["tokio"]` | Custom update source | Registry and polling without a built-in HTTP adapter |

[reqwest](../../../../crates/telegram-reqwest/src/builder.rs) and [ureq](../../../../crates/telegram-ureq/src/lib.rs) maintain separate connection pools. Clones of a client share its pool. Both use native TLS. ureq explicitly selects system root certificates and disables automatic proxy detection. Each JSON or multipart attempt uses a single POST. Both adapters disable redirects and avoid replay after a disconnect. [Async](../../../../crates/telegram-reqwest/tests/files_http.rs) and [blocking](../../../../crates/telegram-ureq/tests/files_http.rs) tests exercise uploads and file downloads.

[`relega-telegram-http`](../../../../crates/telegram-http/src/lib.rs) validates the token, HTTPS or loopback HTTP, path prefix, method names, and form part names. Defaults are 10 seconds to connect and 30 seconds per request. For long polling, the automatic timeout covers Telegram's wait duration plus 5 seconds. An explicit limit that is too short returns `PollTimeout` before sending. Both adapters cap method response bodies at 16 MiB by default, including chunked reads with no known length. [File download limits](../../../../crates/telegram-client/README.md#files-albums-and-downloads) are independent.

On HTTP 429 with `ok: false`, the shared decoder preserves `retry_after`. A gateway 502 without an API envelope yields `TransportError::Status(502)`. The `transient` flag on `ClientError::Transport` signals that connectivity may recover. [Polling](polling.md) uses this flag when reading updates. The [client policy](../../../../crates/telegram-client/README.md#retry) also considers the method. If Telegram processed `sendMessage` before the connection dropped, replay could create another message. The [proposed effect record](../../proposed/architecture/durable-turns.md#effects) belongs to the application or worker outside HTTP.

## Alternatives considered

**reqwest only, including its blocking wrapper.** Works for applications already on Tokio. A standalone synchronous build has a verifiable requirement to exclude Tokio and Hyper from the entire dependency tree, which ureq satisfies.

**ureq only, called from `async fn`.** Blocking reads occupy an executor thread. Offloading to `spawn_blocking` introduces a thread pool and separate cancellation rules for long requests. Actors keep an async client.

**A single HTTP client with a runtime switch.** Consumers pay for both stacks and get different execution models behind one signature. Independent features keep the choice static while still allowing both adapters in the same application for different tasks.

**Two copies of the HTTP rules.** URL validation, error handling, and long-polling timeout margins drift apart across bug fixes. A shared crate keeps these rules separate from both I/O and the portable `relega-telegram-client`.

## Consequences

`cargo relega graph` verifies crate dependency trees and isolated facade builds. Cargo features are additive, so enabling `ureq` alone still keeps the default reqwest feature; minimal builds depend on the features enabled by all consumers of the crate.

Both adapters require `std`, and native TLS depends on platform libraries. [Multipart support in ureq](https://docs.rs/ureq/3.6.0/ureq/#semver-and-unversioned) lives under `unversioned`. Version 3.6.0 is pinned exactly; bumping it affects the [multipart tests](../../../../crates/telegram-ureq/tests/http.rs). `cargo relega test http` also checks the [async path](../../../../crates/telegram-reqwest/tests/http.rs).

Relega diagnostics strip the token, raw URL, and underlying HTTP library error chain. In [ureq tracing](https://github.com/algesten/ureq/blob/3334a22684b9fef6e84753523322886c5bb5b538/src/util.rs#L259-L280), the `TRACE` level exposes the request path. HTTP and proxy logging remain the application's responsibility.
