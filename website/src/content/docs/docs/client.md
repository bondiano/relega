---
title: "Client & Transports"
description: "relega-telegram-client is Relega's transport-independent Telegram Bot API 10.5 client. Every generated method is a plain Rust struct implementing Request with its exact wire…"
---

[`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) is Relega's transport-independent Telegram Bot API 10.5 client. Every generated method is a plain Rust struct implementing `Request` with its exact wire method name and decoded `Request::Output` type — usable inside a full Relega bot or standalone in a CLI, microservice, or `#![no_std]` firmware image.

![Client pipeline: ClientDefaults, Transformers, RequestQueue priority lanes, transport, and error classification](/relega/diagrams/d2/09-client-transport-retry.svg)

Every call flows through the same typed pipeline: `ClientDefaults` fills omitted parameters without overriding explicit fields, `Transformer`s wrap the raw request, `RequestQueue` paces sends across priority lanes (`PreCheckout` ahead of normal traffic and automatic 1000/s `paid_broadcast`), and transport errors classify cleanly into `Transient`, `Permanent`, or `Unknown`.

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
| **Async Tokio (`reqwest`)** | `relega` (default) or `relega-telegram-reqwest` | `relega::telegram(token)?` → `api.execute(req).await?` | Long-polling bots, Axum webhooks, async Tokio services |
| **Blocking sync (`ureq`)** | `relega` (`default-features = false, features = ["ureq"]`) or `relega-telegram-ureq` | `relega::telegram_sync(token)?` → `api.execute_sync(req)?` | CLIs, cron scripts, synchronous workers with zero Tokio dependency |
| **Local `!Send` async** | `relega-telegram-client` (`LocalTransport`) | `api.execute_local(req).await?` | Single-threaded executors, WASM, or transports holding `Rc` |
| **Custom `#![no_std]`** | `relega-telegram-client` (`default-features = false`) | `Client::new(my_transport)` | ESP32 firmware or custom HTTP stacks (see [Embedded & ESP32](/relega/docs/esp32/)) |

### Blocking client without Tokio

```rust
use relega::{client::requests::GetMe, telegram_sync};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api = telegram_sync(std::env::var("BOT_TOKEN")?)?;
    let me = api.execute_sync(GetMe::new())?;
    println!("Bot: {}", me.first_name);
    Ok(())
}
```

### Telegram Test DC and local Bot API servers

Both `ReqwestTransport` and `UreqTransport` share [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) for URL/token validation, timeouts, and 16 MiB response caps:

```rust
use relega::{ReqwestTransport, Telegram, TelegramEnvironment};

let transport = ReqwestTransport::builder(token)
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

let api = relega::telegram(token)?.with_defaults(
    ClientDefaults::new()
        .parse_mode(ParseMode::Html)
        .disable_notification(true),
);
```

### Request transformers (`Transformer`)

Wrap any `Client<T>` with middleware that inspects, logs, modifies, or short-circuits outgoing `RawRequest`s before they hit the transport (`A -> B -> transport -> B -> A`):

```rust
use relega::telegram::client::middleware::transformer_fn;

let api = api.with_transformer(transformer_fn(|req, next| async move {
    let method = req.method;
    let res = next.run(req).await;
    tracing::debug!(method, ok = res.is_ok(), "telegram api call");
    res
}));
```

Call `req.modify_json(|val| { ... })` to rewrite outgoing JSON parameters.

## Files, albums, and bounded downloads

- **Uploads (`InputFile`):** `InputFile::id(...)` and `InputFile::url(...)` send pure JSON; `InputFile::bytes(...)`, `InputFile::path(...)`, `InputFile::reader(...)`, and `InputFile::stream(...)` attach multipart parts with unique `attach://` names.
- **Outbound albums (`Album`):** validates item count (`2..=10`) and media compatibility before reading any bytes:

```rust
use relega::telegram::client::{Album, InputFile, requests::SendMediaGroup};

let album = Album::new()
    .photo(InputFile::id("cached-file-id"))
    .photo(InputFile::path("cover.jpg"))
    .build()?;
api.execute(SendMediaGroup::new(chat_id, album)).await?;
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

- **Priority `RequestQueue` (`relega-tokio`):** enforces Telegram's global and per-chat rate limits with priority lanes so time-critical calls like `answerPreCheckoutQuery` (10-second deadline) jump ahead of background broadcasts. Requests with `.allow_paid_broadcast(true)` automatically use Telegram's 1000/s `paid_broadcast` lane.
- **Checkpointed broadcasts (`Broadcast` / `broadcast_text` / `broadcast_copy`):** supports crash-resumable campaigns via `.checkpoint(store, "campaign-id").checkpoint_every(n).run_checked().await` (with recipient-list fingerprint validation and exclusive locking; enable `relega` feature `storage` for `KvBroadcastCheckpointStore`).
- **Multi-bot & Managed Bots:** share one HTTP connection pool across sibling tokens via `api.with_transport(api.transport().with_token(other_token)?)`, resolve managed bot tokens with [`relega::telegram::client::managed_bot::resolve_managed_bot_token`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/managed_bot.rs), and host N bots inside one shared `(BotId, K)` registry with `multi_bot_registry`, `ActiveBot<Telegram>`, `MultiBotPolling`, and `MultiBotWebhook`.
