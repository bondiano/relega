---
title: "Client & Transports"
description: "relega-telegram-client is Relega's transport-independent Telegram Bot API 10.5 client. Every generated method is a plain Rust struct implementing Request with its exact wire…"
---

[`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) is Relega's transport-independent Telegram Bot API 10.5 client. Every generated method is a plain Rust struct implementing `Request` with its exact wire method name and decoded `Request::Output` type — usable inside a full Relega bot or standalone in a CLI, microservice, or `#![no_std]` firmware image.

![Client pipeline: ClientDefaults, Transformers, RequestQueue priority lanes, transport, and error classification](/relega/diagrams/d2/09-client-transport-retry.svg)

The async `Client<T>` supports optional transformers such as `ClientDefaults` for omitted parameters and `RequestQueue` for pacing. To prioritize checkout, configure a queue rule and select it with `execute_with_rule`. Paid broadcasts use the separate `paid_broadcast` lane when no explicit rule is set.

## Calling Bot API methods

All 194 methods follow the same convention: `::new(...)` takes required parameters in spec order, optional fields use identically named setters, and `api.execute(req)` infers the return type:

```rust
use relega::telegram::client::{Execute, model::Message, requests::SendMessage};

async fn greet<A: Execute<SendMessage>>(api: &A, chat_id: i64) -> Result<Message, A::Error> {
    api.execute(
        SendMessage::new(chat_id, "Hello!")
            .disable_notification(true)
            .protect_content(true),
    )
    .await
}
```

Because `Execute<R>` is per-request, unit tests only need to stub `Execute<SendMessage>` — while the real `Client<T>` implements `Execute<R>` for all 194 requests.

## Choosing a transport and execution mode

`relega-telegram-client` carries zero HTTP or runtime dependencies. Pick the adapter that fits your environment:

| Mode | Crate / Feature | Call | When to use |
| --- | --- | --- | --- |
| **Async Tokio (`reqwest`)** | `relega` (default) or `relega-telegram-reqwest` | `relega::telegram::client_from_token(token)?` → `api.execute(req).await?` | Long-polling bots, Axum webhooks, async Tokio services |
| **Blocking sync (`ureq`)** | `relega` (`default-features = false, features = ["ureq"]`) or `relega-telegram-ureq` | `relega::telegram::sync_client(token)?` → `api.execute_sync(req)?` | CLIs, cron scripts, synchronous workers with zero Tokio dependency |
| **Local `!Send` async** | `relega-telegram-client` (`LocalTransport`) | `api.execute_local(req).await?` | Single-threaded executors, WASM, or transports holding `Rc` |
| **Custom `#![no_std]`** | `relega-telegram-client` (`default-features = false`) | `Client::new(my_transport)` | ESP32 firmware or custom HTTP stacks (see [Embedded & ESP32](/relega/docs/esp32/)) |

### Blocking client without Tokio

```rust
use relega::telegram::{client::requests::GetMe, sync_client};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api = sync_client(std::env::var("BOT_TOKEN")?)?;
    let me = api.execute_sync(GetMe::new())?;
    println!("Bot: {}", me.first_name);
    Ok(())
}
```

### Telegram Test DC and local Bot API servers

Both `ReqwestTransport` and `UreqTransport` share [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) for URL/token validation, timeouts, and 16 MiB response caps:

The logging example below also uses `tracing` 0.1. Set `BOT_TOKEN`. Run each setup snippet inside a function returning `Result<(), Box<dyn std::error::Error + Send + Sync>>` and finish with `Ok(())`.

```rust
use relega::telegram::{ReqwestTransport, Telegram, TelegramEnvironment};

let transport = ReqwestTransport::builder(std::env::var("BOT_TOKEN")?)
    .environment(TelegramEnvironment::Test) // routes to /bot<token>/test/<method>
    .build()?;
let api = Telegram::new(transport);
```

To point at a self-hosted Telegram Bot API server, call `.base_url("http://127.0.0.1:8081")` on the transport builder.

## `ClientDefaults` and request transformers

### Client-wide defaults

[`ClientDefaults`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs) injects global defaults (`parse_mode`, `link_preview_options`, `protect_content`, `disable_notification`, `allow_paid_broadcast`) into every applicable request **without overriding** fields set explicitly on an individual request:

```rust
use relega::telegram::prelude::*;

let api = telegram(std::env::var("BOT_TOKEN")?)?.with_defaults(
    ClientDefaults::new()
        .parse_mode(ParseMode::Html)
        .disable_notification(true),
);
```

### Request transformers (`Transformer`)

Wrap any `Client<T>` with middleware that inspects, logs, modifies, or short-circuits outgoing `RawRequest`s before they hit the transport (`A -> B -> transport -> B -> A`):

```rust
use relega::telegram::{Telegram, client::middleware::transformer_fn};

fn with_logging(api: Telegram) -> Telegram {
    api.with_transformer(transformer_fn(|req, next| {
        Box::pin(async move {
            let method = req.method;
            let res = next.run(req).await;
            tracing::debug!(method, ok = res.is_ok(), "telegram api call");
            res
        })
    }))
}
```

Call `req.modify_json(|val| { ... })` to rewrite outgoing JSON parameters.

## Files, albums, and bounded downloads

- **Uploads (`InputFile`):** `InputFile::id(...)` and `InputFile::url(...)` send pure JSON; `InputFile::bytes(...)`, `InputFile::path(...)`, `InputFile::reader(...)`, and `InputFile::stream(...)` attach multipart parts with unique `attach://` names.
- **Outbound albums (`Album`):** validates item count (`2..=10`) and media compatibility before reading any bytes:

```rust
use relega::telegram::prelude::*;
use relega::telegram::client::requests::SendMediaGroup;

async fn send_album(api: &Telegram, chat_id: i64) -> Result<(), BotError> {
    let album = Album::new()
        .photo(InputFile::id("cached-file-id"))
        .photo(InputFile::path("cover.jpg"))
        .build()?;
    api.execute(SendMediaGroup::new(chat_id, album)).await?;
    Ok(())
}
```

- **Downloads (`DownloadOptions`):** bounded chunked downloads defaulting to 50 MiB max and 64 KiB chunks, with atomic temp-file rename and cleanup on error/cancel (`download_bytes`, `download_to_file`, `download_stream`, and `*_sync` on `relega-telegram-ureq`).

## Error classification and retry safety

By default `Client::new(transport)` performs **one attempt**. Inspect every failure through `ClientError`:

| Helper | Meaning |
| --- | --- |
| `err.outcome()` | `Outcome::Transient`, `Outcome::Permanent`, or `Outcome::Unknown` |
| `err.classify()` | Structured `ApiErrorKind` (`RateLimited`, `Unauthorized`, `Forbidden`, `BadRequest`, `Migrated`, etc.) |
| `err.retry_after()` | `Duration` parsed from Telegram HTTP `429` `retry_after` |
| `err.migrate_to_chat_id()` | Target supergroup ID when a group upgraded |
| `err.is_bot_blocked()` / `err.is_message_not_modified()` | Semantic predicates checking Telegram status + description together |

:::caution[Warning]
**Idempotency matters on disconnects.** If a connection drops while waiting for `getMe`, `method_info::is_idempotent("getMe")` is `true` and `RetryPolicy::telega()` retries safely. If a connection drops mid-`sendMessage`, the outcome is `Outcome::Unknown` — Telegram may already have delivered the message. For critical notifications or payment confirmations, use a durable outbox (`SqliteDurableHost` / `PostgresDurableHost`) and reconcile `Unknown` explicitly instead of blindly replaying POSTs. See [Messaging & Recovery](/relega/docs/messaging/#delivery).
:::

## Outbound pacing, broadcasts, and multi-bot

- **Priority `RequestQueue` (`relega-tokio`):** limits calls globally and per chat. [Configure a rule](/relega/docs/flood-limits/) for `answerPreCheckoutQuery` so checkout requests take priority over background broadcasts.
- **Checkpointed broadcasts (`Broadcast` / `broadcast_text` / `broadcast_copy`):** supports crash-resumable campaigns via `.checkpoint(store, "campaign-id").checkpoint_every(n).run_checked().await` (with recipient-list fingerprint validation and exclusive locking; enable `relega` feature `storage` for `KvBroadcastCheckpointStore`).
- **Multi-bot & Managed Bots:** share one HTTP connection pool across sibling tokens via `api.with_transport(api.transport().with_token(other_token)?)`, resolve managed bot tokens with [`relega::telegram::client::managed_bot::resolve_managed_bot_token`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/managed_bot.rs), and host N bots inside one shared `(BotId, K)` registry with `multi_bot_registry`, `ActiveBot<Telegram>`, `MultiBotPolling`, and `MultiBotWebhook`.
