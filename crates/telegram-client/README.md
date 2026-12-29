# relega-telegram-client

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Bot API](https://img.shields.io/badge/Bot%20API-10.5-26A5E4)](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json)
[![no_std](https://img.shields.io/badge/no__std-opt--in-0f766e)](https://github.com/bondiano/relega/blob/main/crates/telegram-client/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Standalone, transport-independent Telegram Bot API 10.5 client covering all 194 typed requests — with async (`Send`), blocking sync, `!Send` local, and `#![no_std]` execution modes.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/telegram-client.png" alt="relega-telegram-client — glowing white-and-cobalt paper plane docked on a modular two-pin cosmic electrical relay launcher" width="220" />
  <br />
  <sub><em><code>relega-telegram-client</code> — one transport-independent Bot API 10.5 client for async, sync, local, and <code>#![no_std]</code> code.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-telegram-client">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#choosing-an-execution-mode">Execution modes</a> ·
  <a href="#files-albums-and-downloads">Files &amp; downloads</a> ·
  <a href="#retry">Retries &amp; queues</a> ·
  <a href="#verification">Verification</a>
</p>

## Why relega-telegram-client?

Bot API clients typically bind every request struct to one HTTP library and async runtime, hide duplicate-send hazards behind automatic retries, and pull the entire bot framework just to call `sendMessage`.

`relega-telegram-client` keeps the Bot API surface self-contained and honest about failure modes:

- **Zero HTTP or runtime lock-in.** Depends only on `relega-telegram-types`, `serde`, `serde_json`, and `thiserror` (plus opt-in `metrics`). Plug in async [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md), blocking [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md), a `!Send` local transport (`Rc`/WASM), or a test mock without changing request code ([ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/client.md)).
- **All 194 Bot API 10.5 requests generated & validated.** Request builders, multipart uploads, and response decoders are [generated](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/generated.rs) from [`codegen/telegram/api.json`](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json); invalid batch elements report exact indices (`result[1]`) and never return a partially decoded batch.
- **Explicit retry & `Outcome::Unknown` semantics.** `Client::new(transport)` makes one attempt. Retries are opt-in and respect the generated idempotency table, surfacing `Outcome::Unknown` whenever a `sendMessage` response is lost so callers never silently double-send.
- **Composable transformers without changing the client type.** Chain `ClientDefaults`, callback-answer tracking, `getMe` caching, retry policies, and Tokio outbound priority queues directly on `Client<T>`.

Use `relega-telegram-client` standalone (paired with `relega-telegram-reqwest` or `relega-telegram-ureq`) when you only need a typed Bot API client; through the [`relega`](https://github.com/bondiano/relega/blob/main/README.md) facade it is exposed as `relega::telegram::client` (with `relega::telegram::client_from_token(token)?` and `relega::telegram::sync_client(token)?`, or `telegram(token)?` via `relega::telegram::prelude::*`).

## It provides

- **All 194 typed Bot API 10.5 requests** ([`generated.rs`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/generated.rs)) — required fields in `new(...)` in spec order, optional setters preserving explicit `false`/`0`/`vec![]` (`type` mapped to `kind`), and models re-exported as `relega_telegram_client::model`
- **Three execution modes on one `Client<T>`** — async `Execute<R>` (`Transport`), blocking `execute_sync` (`SyncTransport`), and `!Send` `execute_local` (`LocalTransport`)
- **Files, albums & bounded downloads** — `InputFile::{id, url, bytes, path, reader, stream}`, validated [`Album`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/album.rs), unique `attach://` multipart encoding, and 50 MiB / 64 KiB bounded [`DownloadOptions`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/download.rs) with temp-file atomic rename and cleanup
- **High-level Bot API 10.5 helpers** — [`reply`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/reply.rs), [`rich`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/rich.rs) multipart uploads, throttled text & native Bot API 10.5 draft [`stream`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/stream.rs)ing, [`managed_bot`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/managed_bot.rs) token validation, paginated [`inline`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/inline.rs) results, Stars/fiat [`payments`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/payments.rs), outbound [`reactions`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/reactions.rs), [`chat_action`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/chat_action.rs) indicators, type-erased [`DynClient`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/dyn_client.rs), and opt-in Prometheus [`metrics`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/metrics_hook.rs)
- **Middleware & error classification** — [`Transformer`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs), `ClientDefaults`, `CallbackAnswerTracker`, `GetMeCache`, `ClientError::{classify, outcome, retry_after, migrate_to_chat_id, is_bot_blocked, is_message_not_modified}`, and [`RetryPolicy::telega()`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/retry.rs)

## Quick start

```toml
[dependencies]
relega-telegram-client = { path = "../relega/crates/telegram-client" }
```

```rust
use relega_telegram_client::{
    Client, ClientError, Execute, Transport,
    requests::{GetMe, GetUpdates, SendMessage},
};

async fn demo<T: Transport>(api: &Client<T>) -> Result<(), ClientError<T::Error>> {
    let me = api.execute(GetMe::new()).await?;
    let updates = api.execute(GetUpdates::new().limit(10).timeout(30)).await?;
    for update in updates {
        if let Some(message) = update.message.as_deref() {
            let reply = SendMessage::in_context(message, &me.first_name)
                .disable_notification(true);
            api.execute(reply).await?;
        }
    }
    Ok(())
}
```

This fetches a single batch of updates; the polling loop and offset live in the application or [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md). If an element in valid JSON fails to decode as `Update`, `ClientError::Decode` reports its zero-based index (for example `result[1]`) and never returns a partial batch.

## Architecture

Every request flows through defaults, composable transformers, and optional pacing/retry wrappers before hitting a pluggable transport, classifying every failure into `Transient`, `Permanent`, or `Unknown`.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/09-client-transport-retry.svg" alt="Client middleware, priority queue, transport, and error-outcome pipeline" width="520" />
  <br />
  <sub><em>Request execution, transformer chain, priority lanes, and failure classification (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/09-client-transport-retry.d2">D2 source</a> · see also <a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/10-draft-streaming.svg">Bot API 10.5 draft streaming</a>).</em></sub>
</p>

```text
Handler / Ctx (Execute<R>)
└── Client<T>
    ├── ClientDefaults (default parse_mode, link_preview, etc.)
    ├── Transformers (GetMeCache -> CallbackAnswerTracker -> RequestQueue -> Retry)
    └── Transport / SyncTransport / LocalTransport (reqwest / ureq / custom / mock)
        └── Outcome::{Transient (retry if idempotent), Permanent, Unknown (reconcile)}
```

<a id="choosing-an-execution-mode"></a>

## Choosing an execution mode

| Application transport | Call | Requirements |
| --- | --- | --- |
| `Transport` | `api.execute(GetMe::new()).await?` | Transport implements `Sync`, future implements `Send`; suitable for bot handlers |
| `SyncTransport` | `api.execute_sync(GetMe::new())?` | Synchronous call on the current thread; no executor required |
| `LocalTransport` | `api.execute_local(GetMe::new()).await?` | Transport and future may use `Rc` or local state without `Send` or `Sync` |

In all three modes, construct the client with `Client::new(transport)`. Each transport implements `post_json` and optionally `post_multipart`. Shared code validates parameters and attachments, serializes the request, and decodes the response; [independence tests](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/independent.rs) exercise `Rc` and runtime-free JSON, multipart, and error paths.

## Addressing and results

```rust
use relega_telegram_client::requests::{EditMessageText, SendMessage};

let channel = SendMessage::new("@news", "Update").protect_content(true);
let ephemeral = SendMessage::for_callback("query-7", "Done");
let edit = EditMessageText::new().chat_id(42).message_id(7).text("Updated");
let inline = EditMessageText::new().inline_message_id("inline-5").text("Updated");
```

- When responding to a callback query, call `AnswerCallbackQuery` separately to clear the spinner.
- Seven editing and score-update methods return `MessageOrBoolean`; match `MessageOrBoolean::Message(message)` vs. `MessageOrBoolean::Boolean(ok)`. A mismatched response yields `ClientError::Decode`.
- Direct field shapes (`SendMessage.chat_id: Option<ChatId>`, four-variant `ReplyMarkup`) and Gleam/Telega mappings are documented in [`PORTING.md`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/PORTING.md).

<a id="files-albums-and-downloads"></a>

## Files, albums, and downloads

```rust
use relega_telegram_client::{Album, InputFile, requests::{SendMediaGroup, SendPhoto}};

let cached = SendPhoto::new(42, InputFile::id("file-id"));
let upload = SendPhoto::new(42, InputFile::bytes("photo.jpg", vec![1, 2, 3]));
let album = Album::new()
    .photo(InputFile::id("cached"))
    .video(InputFile::path("clip.mp4"))
    .photo(InputFile::bytes("cover.jpg", vec![4, 5, 6]))
    .build()?;
let req = SendMediaGroup::new(42, album);
```

- `InputFile::id` and `url` stay in JSON; `bytes` (and with `std`: `path`, `reader`, `stream`) create unique `attach://` multipart parts. Use `.filename(...)` and `.mime_type(...)` for upload metadata.
- Reusing a consumed one-shot body on retry returns `ClientError::NonReplayable`; reopening a file only replays bytes and can still duplicate a message.
- Downloads require `std`. [`DownloadOptions`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/download.rs) defaults to a 50 MiB cap and 64 KiB chunks; disk helpers rename a temp file on completion and clean up on error or cancellation.

| Transport | Read chunks | Collect bytes | Save to disk |
| --- | --- | --- | --- |
| `FileDownload` (`reqwest`) | `download_stream` | `download_bytes` | `download_to_file` |
| `SyncFileDownload` (`ureq`) | `download_reader_sync` | `download_bytes_sync` | `download_to_file_sync` |

Synchronous helpers take `DownloadOptions` as the last argument; async custom limits use the `_with` variants.

<a id="retry"></a>

## Transformers, retries, and outbound queues

### Handling failed requests

`Client::new(transport)` makes one attempt. Inspect `ClientError::classify()`, `outcome()`, `retry_after()`, and `migrate_to_chat_id()`.

| Failure | `outcome()` | Caller action |
| --- | --- | --- |
| Telegram 429 | `Transient` | Respect `retry_after` and your retry budget |
| Invalid request | `Permanent` | Correct the input |
| Network drop or 5xx for `getMe` | `Transient` | Retry with backoff |
| Lost response, 5xx, or malformed success body for `sendMessage` | `Unknown` | Preserve uncertainty — Telegram may already have sent the message |

With `std`, chain `.with_transformer(...)`, `.with_default_parse_mode(...)`, `.with_defaults(ClientDefaults::new()...)`, `.with_callback_answer_tracker(...)`, `.with_get_me_cache(...)` (with `.invalidate()`), or `.with_retry(policy, sleeper)` directly on `Client<T>`.

- `RetryPolicy::telega()` allows 4 total attempts, 1 s base delay, 30 s backoff cap, upper-half jitter, and `retry_after` up to 60 s. Network and server errors default to `RetryOn::OnlyIdempotent` (`Never` disables; `Always` can duplicate writes). Synchronous code can use `retry::execute_sync_with_retry`.
- Direct `Client<T>` calls stay stateless and surface `Outcome::Unknown`; for durable outbox persistence, `BlockedByUnknown` gating, and authorized reconciliation ([Messaging & Delivery](https://github.com/bondiano/relega/blob/main/docs/messaging.md#delivery)), use [`SqliteDurableHost`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md), [`PostgresDurableHost`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md), or [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md).

<a id="outbound"></a>

### Sharing a priority queue between replies and broadcasts

Outbound queuing (`relega_tokio::queue`) and mass broadcasts (`relega_tokio::broadcast`) live in [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) and attach to `Client<T>` as a standard [`Transformer`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs):

```rust
use relega_telegram_client::{requests::SendMessage, retry::RetryPolicy};
use relega_tokio::{
    TokioSleeper,
    broadcast::Broadcast,
    queue::{QueueConfig, QueueRule, RequestQueue},
};
use std::time::Duration;

async fn notify(token: String, recipient_ids: Vec<i64>) -> Result<(), Box<dyn std::error::Error>> {
    let queue = RequestQueue::new(
        QueueConfig::telegram()
            .max_queue_size(Some(256))
            .rule(QueueRule::new("bulk", 25, Duration::from_secs(1), 10)),
    );
    let api = relega_telegram_reqwest::telegram(token)?
        .with_retry(RetryPolicy::telega(), TokioSleeper)
        .with_transformer(queue);

    let handle = Broadcast::from_iter(api.clone(), recipient_ids.into_iter(), |c, id| async move {
        c.execute_with_rule("bulk", SendMessage::new(id, "News")).await
    })
    .start()?;
    let report = handle.wait().await;
    println!("Sent {}, failed {}", report.sent.len(), report.failed.len());
    Ok(())
}
```

`QueueConfig::telegram()` configures burst pacing, 30 admissions/s overall, 100 in flight, 1/s per numeric private chat, 20/min per group, and 60 s idle chat-counter expiry (`Pacing::Smooth` spreads admissions; `@username` lacks a numeric key; `getUpdates` bypasses the queue). Attaching `RequestQueue` via `.with_transformer(...)` holds one permit per call through retry backoff. `broadcast_text(api, ids, "News")` defaults to 25 recipients/s and retries a final 429 once after one broadcast window (`report.retried_429`, `report.failed`; see [virtual-clock queue tests](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/queue_broadcast.rs)).

## Features & boundaries

| Feature | Default | Enables |
| --- | --- | --- |
| `std` | yes | File path/reader/stream uploads, downloads, transformers, `ClientDefaults`, retry loop |
| `serde-deserialize` | no | `Deserialize` on generated request structs (used by `relega-testing` typed `expect_call::<R>()`) |
| `metrics` | no | Prometheus instrumentation via `metrics` (`src/metrics_hook.rs`) |

- Without default features, `relega-telegram-client` builds in `#![no_std]` + `alloc`.
- [`cargo relega graph`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) forbids any dependency between `relega-telegram-client` and `relega-core` in either direction, and keeps HTTP/Tokio crates out of `relega-telegram-client`.
- **Error redaction:** formatting `ClientError::Transport` hides raw transport causes unless the adapter supplies a safe summary via `Transport::error_message`; the cause stays accessible by matching `ClientError::Transport { cause, .. }`.
- **Offline schema checks vs. live feature access:** Offline client and contract tests verify validation, JSON/multipart encoding, and decoding against Bot API 10.5; live access to restricted Telegram features remains subject to server-side enablement.

## Verification

```sh
cargo relega codegen --check
cargo relega test client
```

Key suites: [addressing & Bot API 10.5](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/client.rs) · [13 Telega API cases](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/telega_api.rs) · [files, albums & downloads](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/files.rs) · [transformers & retries](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/middleware_retry.rs) · [all 194 methods contract check](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/contract.rs) · [test transport](https://github.com/bondiano/relega/blob/main/crates/testing/src/mock.rs).

## Related crates & docs

- [Client & Transports Guide](https://github.com/bondiano/relega/blob/main/docs/client.md) · [Bot API 10.5](https://github.com/bondiano/relega/blob/main/docs/bot-api-10.5.md) · [Client Independence ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/client.md) · [Porting Notes](https://github.com/bondiano/relega/blob/main/crates/telegram-client/PORTING.md)
- Transports & sibling crates: [`relega-telegram-types`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md) · [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) · [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md) · [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) · [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
