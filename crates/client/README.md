# relega-client

[Project](../../README.md) · [Architecture](../../docs/architecture.md) · [Telegram Guide](../../docs/telegram-guide.md) · [Messaging](../../docs/messaging.md)

Standalone Telegram Bot API 10.5 client. All 194 request types, their parameters, and their outputs are [generated](src/generated.rs) from the [contract](../../codegen/api.json). The crate can be used on its own (including `#![no_std]` with `default-features = false`). Models are exposed as `relega_client::model`, and through the facade the client is available as `relega::client`.

The crate does not pull in an HTTP client or a runtime. For networking, use the async [`relega-reqwest`](../reqwest/README.md) or the synchronous [`relega-ureq`](../ureq/README.md). The facade constructs them with `relega::telegram(token)?` and `relega::telegram_sync(token)?`, respectively. For a custom transport, use `Client::new(transport)`. [ADR on client independence](../../docs/decisions/accepted/architecture/client.md).

In addition to generated requests, the crate provides typed helpers for [`reply`](src/reply.rs), Bot API 10.x [`rich`](src/rich.rs) multipart uploads, throttled text and native Bot API 10.5 draft [`stream`](src/stream.rs)ing, [`managed_bot`](src/managed_bot.rs) token validation, paginated [`inline`](src/inline.rs) results, Stars/fiat [`payments`](src/payments.rs), outbound [`reactions`](src/reactions.rs), [`chat_action`](src/chat_action.rs) indicators, and opt-in Prometheus [`metrics`](src/metrics_hook.rs).

## Calling a method

```rust
use relega_client::{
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

This fetches a single batch of updates. The polling loop and offset are managed by the application or [`relega-tokio`](../tokio/README.md). If an element in valid JSON fails to decode as `Update`, `ClientError::Decode` reports its zero-based index, such as `result[1]`. The client never returns a partially decoded batch.

`new` takes required fields in specification order. Optional fields have identically named setter methods. Omitted parameters are absent from JSON; explicit `false`, `0`, and `vec![]` are preserved. The `type` field is named `kind` in Rust.

## Choosing an execution mode

| Application transport | Call | Requirements |
| --- | --- | --- |
| `Transport` | `api.execute(GetMe::new()).await?` | Transport implements `Sync`, future implements `Send`. Suitable for bot handlers |
| `SyncTransport` | `api.execute_sync(GetMe::new())?` | Synchronous call on the current thread; no executor required |
| `LocalTransport` | `api.execute_local(GetMe::new()).await?` | Transport and future may use `Rc` or other local state without `Send` or `Sync` |

In all three cases, the client is constructed with `Client::new(transport)`. Each transport requires `post_json` and optionally implements `post_multipart`. Shared code validates parameters and attachments, serializes the request, and decodes the response. The request itself determines the output type. The transport chooses the HTTP library and I/O mechanism. A local transport is supplied by the application. For synchronous requests, use the ready-made `ureq` adapter or a custom one. [Examples with `Rc` and without a runtime](tests/independent.rs) cover JSON, multipart, and errors.

## Addressing and results

```rust
use relega_client::requests::{EditMessageText, SendMessage};

let channel = SendMessage::new("@news", "Update").protect_content(true);
let ephemeral = SendMessage::for_callback("query-7", "Done");
let edit = EditMessageText::new().chat_id(42).message_id(7).text("Updated");
let inline = EditMessageText::new().inline_message_id("inline-5").text("Updated");
```

When sending in response to a callback, call `AnswerCallbackQuery` separately to dismiss the loading indicator. Seven editing and score-update methods return `MessageOrBoolean`. Match the result against `MessageOrBoolean::Message(message)` or `MessageOrBoolean::Boolean(ok)`. A mismatched response type produces `ClientError::Decode`.

Changes from the prototype affect direct field access. `SendMessage.chat_id` now has type `Option<ChatId>`, and `reply_markup` accepts four `ReplyMarkup` variants. `new`, `keyboard`, `in_context`, and `CopyMessage::new` remain unchanged. See the [porting notes](PORTING.md) for the full list of changes and Gleam mapping.

## Files, albums, and downloads

```rust
use relega_client::{Album, InputFile, requests::{SendMediaGroup, SendPhoto}};

let cached = SendPhoto::new(42, InputFile::id("file-id"));
let upload = SendPhoto::new(42, InputFile::bytes("photo.jpg", vec![1, 2, 3]));
let album = Album::new()
    .photo(InputFile::id("cached"))
    .video(InputFile::path("clip.mp4"))
    .photo(InputFile::bytes("cover.jpg", vec![4, 5, 6]))
    .build()?;
let req = SendMediaGroup::new(42, album);
```

`InputFile::id` and `url` keep the request in JSON. `bytes` adds a multipart attachment. With `std` (the default), `path`, `reader` and `stream` also supply uploads. Each part gets a unique `attach://` name. Use `.filename(...)` and `.mime_type(...)` for upload metadata. A retry that would reuse a consumed one-shot body returns `ClientError::NonReplayable`. Reopening a file only solves body replay. A second send can still create a second message.

Downloads require `std`. [`DownloadOptions`](src/download.rs) defaults to a 50 MiB total limit and 64 KiB chunks. The bytes helpers collect the whole file. Disk helpers rename a temporary file on completion and clean up on error or cancellation.

| Transport | Read chunks | Collect bytes | Save to disk |
| --- | --- | --- | --- |
| `FileDownload` (reqwest) | `download_stream` | `download_bytes` | `download_to_file` |
| `SyncFileDownload` (ureq) | `download_reader_sync` | `download_bytes_sync` | `download_to_file_sync` |

The synchronous helpers take `DownloadOptions` as the last argument. For custom limits on async calls use the corresponding `_with` methods.

## Transformers, errors, retries, queue, and broadcast

<a id="retry"></a>

### How to handle a failed request

`Client::new(transport)` makes one attempt. On any client, inspect `ClientError::classify()`, `outcome()`, `retry_after()` and `migrate_to_chat_id()`. Predicates such as `is_bot_blocked()` and `is_message_not_modified()` check Telegram's code and description together.

| Failure | `outcome()` | Caller action |
| --- | --- | --- |
| Telegram 429 | `Transient` | Respect the requested delay and your retry budget |
| Invalid request | `Permanent` | Correct the input |
| Network drop or 5xx for `getMe` | `Transient` | Retry with backoff |
| Lost response, 5xx or malformed success body for `sendMessage` | `Unknown` | Preserve the uncertainty. Telegram may already have sent the message |

With `std`, chain `.with_transformer(...)`, `.with_default_parse_mode(...)`, `.with_defaults(ClientDefaults::new()...)`, `.with_callback_answer_tracker(...)`, or `.with_get_me_cache(...)` (with `.invalidate()`) directly on `Client<T>` without changing its type. Retries require an explicit policy via `.with_retry(policy, sleeper)` (`relega_client::retry`). `RetryPolicy::telega()` allows four attempts in total, a 1 s base delay, a 30 s backoff cap and upper-half jitter. It accepts `retry_after` up to 60 s. Network errors and server errors each default to `RetryOn::OnlyIdempotent` in this profile. `Never` disables the corresponding retries and `Always` can duplicate writes. Rate limits have their own rule. Synchronous code can use `retry::execute_sync_with_retry`.

The [method table](../types/src/generated/method_info.rs) only guides retries. [`sendMessage`](https://core.telegram.org/bots/api#sendmessage) does not take a domain command ID. Direct `Client<T>` calls stay stateless and surface `Outcome::Unknown` to the caller; for durable outbox persistence, `BlockedByUnknown` gating, and authorized reconciliation (see [Messaging & Delivery](../../docs/messaging.md#delivery) and [Storage](../../docs/storage.md)), use [`SqliteDurableHost`](../sqlite/src/durable.rs), [`PostgresDurableHost`](../postgres/README.md), or [`relega-cluster-net`](../cluster-net/src/delivery.rs) (see [`logged_effects.rs`](../sqlite/tests/logged_effects.rs) and [`examples/store`](../../examples/store/README.md)).

<a id="outbound"></a>

### Share a queue between replies and a broadcast

Outbound queuing (`relega_tokio::queue`) and mass broadcasts (`relega_tokio::broadcast`) live in [`relega-tokio`](../tokio/README.md) on top of Tokio's native timers and `Notify`, and attach to `Client<T>` as a standard [`Transformer`](src/middleware.rs). Call this function inside Tokio with your bot token and the IDs of subscribed chats. The default rule handles interactive requests. The second rule gives bulk sends lower priority.

```rust
use relega_client::{requests::SendMessage, retry::RetryPolicy};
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
    let api = relega_reqwest::telegram(token)?
        .with_retry(RetryPolicy::telega(), TokioSleeper)
        .with_transformer(queue);

    let handle = Broadcast::from_iter(api.clone(), recipient_ids.into_iter(), |c, id| async move {
        c.execute_with_rule("bulk", SendMessage::new(id, "News"))
            .await
    })
    .start()?;
    println!("Processed {}", handle.progress().done);
    // Call handle.cancel() to stop before the next recipient.
    let report = handle.wait().await;
    println!("Sent {}, failed {}", report.sent.len(), report.failed.len());
    Ok(())
}
```

`QueueConfig::telegram()` starts with one rule, burst pacing, 30 admissions/s overall, 100 in flight, 1/s per numeric private chat and 20/min per group. Idle chat counters expire after 60 s. Choose `Pacing::Smooth` to spread admissions. Multiple priority tiers activate a reserve. Set `max_queue_size` to bound waiting requests. `@username` lacks a numeric per-chat key, and `getUpdates` bypasses this queue. Attaching `RequestQueue` via `.with_transformer(...)` acquires one permit per call and holds it through retry backoff. Count HTTP attempts separately when monitoring load.

For a simple list, `broadcast_text(api, ids, "News")` uses the default rule. Broadcasts default to 25 recipients/s. After a final Telegram 429 the runner waits **one broadcast window** and calls the send function once more, with a fresh client attempt budget. This wait can be shorter than `retry_after`. Inspect `report.retried_429` and `report.failed`. A lazy source limits read-ahead, while the report retains individual results. Progress and queued work live in memory. See the [virtual-clock examples](../tokio/tests/queue_broadcast.rs).

## Testing

To mock a handler, implementing only the required `Execute<R>` is enough. To verify actual JSON wire payloads, pass a test `Transport` to `Client::new`. The transport owns the token, returns the response body—including Telegram errors with `retry_after`—and must not log private URLs. By default, the client hides the underlying transport error cause when formatting. An adapter may supply a safe summary via `Transport::error_message`. The original error remains accessible by matching `ClientError::Transport { cause, .. }`.

**Offline schema checks vs. live feature access:** Offline client and contract tests verify request validation, wire JSON/multipart encoding, and response decoding against the pinned Bot API 10.5 specification (including widgets, unique gifts, paid media, and reactions). Passing offline shape checks does not imply that a given bot account has live Telegram access or enablement for restricted platform features; live delivery remains subject to Telegram's server-side checks.

- [Single-method mock, addressing, and Bot API 10.5 requests](tests/client.rs)
- [13 examples from Telega tests](tests/telega_api.rs)
- [Files, albums, MIME validation, and bounded downloads](tests/files.rs)
- [Transformers, error classification, and retry policies](tests/middleware_retry.rs)
- [Outbound queue and broadcast (virtual-clock Tokio tests)](../tokio/tests/queue_broadcast.rs)
- [Contract verification across all 194 methods against JSON](src/contract.rs)
- [Ready-made test transport and call log](../testing/src/mock.rs)

```sh
cargo relega codegen --check
cargo relega test client
```
