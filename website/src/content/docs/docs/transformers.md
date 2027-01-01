---
title: "Bot API Transformers"
description: "Intercept, inspect, mutate, cache, pace, or mock outgoing Telegram Bot API calls using Relega's Transformer middleware pipeline on Client<T>."
sidebar:
  label: "Bot API Transformers"
---

Every outgoing Bot API call made through `Client<T>` — whether from `ctx.answer(...)`, a `dialog!`, or a direct `api.execute(SendMessage::new(...))` — passes through an ordered chain of [`Transformer`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs)s before hitting the HTTP transport.

## Execution Order

Transformers execute in **registration order** around the transport (`A -> B -> transport -> B -> A`):

```text
api.execute(req)
  │  serialize + validate
  ▼
Transformer A (before)
  ▼
Transformer B (before)
  ▼
RetryPolicy + Transport (HTTP POST)
  ▲
Transformer B (after)
  ▲
Transformer A (after)
  ▼
decode Request::Output
```

Notice that `RetryPolicy` runs at the terminal step **inside** the transformer stack. That means:
- A `RequestQueue` transformer acquires its pacing permit once while retries run inside that permit.
- A `ClientDefaults` transformer mutates the JSON payload once before all retry attempts.
- A logging or metrics transformer sees the final result after retries settle.

## Built-In Transformers

Relega ships five production transformers ready to attach on `Client<T>`:

| Transformer | Convenience Method | What It Does |
| --- | --- | --- |
| `ClientDefaults` | `.with_defaults(ClientDefaults::new()...)` | Injects default `parse_mode`, `link_preview_options`, `protect_content`, `disable_notification`, and `allow_paid_broadcast` without overriding fields set explicitly on a request |
| `DefaultParseMode` | `.with_default_parse_mode(ParseMode::Html)` | Lightweight parse-mode-only default (skips requests that already set `parse_mode` or explicit `entities` / `caption_entities`) |
| `GetMeCache` | `.with_get_me_cache(GetMeCache::new())` | Short-circuits repeated `getMe` calls with the cached raw JSON response (call `.invalidate()` to refresh) |
| `CallbackAnswerTracker` | `.with_callback_answer_tracking()` | Observes direct `answerCallbackQuery` calls so `auto_callback_answer()` never sends duplicate answers |
| `RequestQueue` | `.with_transformer(queue)` | Enforces global, per-chat, priority, and `paid_broadcast` outbound rate limits (see [Flood Limits](/relega/docs/flood-limits/)) |

## Writing Custom Transformers

### Quick Closure with `transformer_fn`

Use `transformer_fn` when you do not need a dedicated struct. Each invocation receives a [`RawRequest`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs) (`method`, `payload`, `target_chat_id`, `rule`, `paid_broadcast`) and `Next<'a>`:

The logging example uses `tracing` 0.1, the JSON example uses `serde_json` 1, and the queue example needs the `tokio` feature on `relega`. Set `BOT_TOKEN`. Run each setup snippet inside a function returning `Result<(), Box<dyn std::error::Error + Send + Sync>>` and finish with `Ok(())`.

```rust
use std::time::Instant;
use relega::telegram::client::middleware::transformer_fn;

let api = relega::telegram::client_from_token(std::env::var("BOT_TOKEN")?)?.with_transformer(transformer_fn(
    |req, next| {
        Box::pin(async move {
            let method = req.method;
            let chat_id = req.target_chat_id;
            let started = Instant::now();

            let result = next.run(req).await;

            tracing::info!(
                method,
                ?chat_id,
                elapsed_ms = started.elapsed().as_millis(),
                ok = result.is_ok(),
                "telegram bot api call"
            );
            result
        })
    },
));
```

### Modifying Outgoing JSON Parameters

Call `req.modify_json(|val| ...)` to inspect or mutate the serialized JSON object (works transparently for both pure JSON calls and multipart uploads, because `Payload::Multipart` stores parameters separately from binary parts):

```rust
use relega::telegram::client::middleware::transformer_fn;
use relega::telegram::client::ClientError;

let api = relega::telegram::client_from_token(std::env::var("BOT_TOKEN")?)?;
let api = api.with_transformer(transformer_fn(|mut req, next| {
    Box::pin(async move {
        if req.method == "sendMessage" {
            req.modify_json(|params| {
                if params.get("protect_content").is_none() {
                    params["protect_content"] = serde_json::json!(true);
                }
            })
            .map_err(|source| ClientError::Encode {
                method: req.method,
                source,
            })?;
        }
        next.run(req).await
    })
}));
```

### Short-Circuiting or Aborting Requests

A transformer does not have to call `next.run(req)`:

- **Short-circuit with a synthetic response:** return `Ok(br#"{"ok":true,"result":true}"#.to_vec())` (for example in a cache hit or dry-run mode).
- **Cancel a call before it leaves the process:** return `Err(ClientError::Aborted { method: req.method, reason: "maintenance mode".into() })`.

### Stateful Struct Implementing `Transformer`

For reusable transformers carrying configuration or shared state, implement the `Transformer` trait directly:

This example only blocks methods starting with `send`, `delete`, or `ban`. Other writes, such as `editMessageText`, still pass through.

```rust
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use relega::telegram::client::middleware::{Next, RawRequest, TransformFuture, Transformer};
use relega::telegram::client::ClientError;

#[derive(Clone)]
pub struct ReadOnlyGuard {
    enabled: Arc<AtomicBool>,
}

impl Transformer for ReadOnlyGuard {
    fn transform<'a>(&'a self, req: RawRequest, next: Next<'a>) -> TransformFuture<'a> {
        Box::pin(async move {
            let is_write = req.method.starts_with("send")
                || req.method.starts_with("delete")
                || req.method.starts_with("ban");
            if is_write && self.enabled.load(Ordering::Relaxed) {
                return Err(ClientError::Aborted {
                    method: req.method,
                    reason: String::from("bot is in read-only maintenance mode"),
                });
            }
            next.run(req).await
        })
    }
}
```

## Credential Safety (`OpaqueError`)

Inside a transformer, transport failures arrive as `ClientError<OpaqueError>`. `OpaqueError`'s `Display` and `Debug` implementations intentionally omit the underlying HTTP error chain so that logging a failed request inside custom middleware can **never** leak a bot token embedded in the request URL.

## Composing Multiple Transformers

Attach transformers in order from outermost to innermost:

```rust
use relega::telegram::prelude::*;
use relega::telegram::client::{middleware::Transformer, retry::RetryPolicy};
use relega::runtime::{TokioSleeper, queue::RequestQueue};

fn configure(api: Telegram, audit_logger: impl Transformer + 'static, queue: RequestQueue) -> Telegram {
    api.with_defaults(ClientDefaults::new().parse_mode(ParseMode::Html))
        .with_get_me_cache(GetMeCache::new())
        .with_transformer(audit_logger)
        .with_transformer(queue)
        .with_retry(RetryPolicy::telega(), TokioSleeper)
}
```

Need transport-level customization (such as HTTP/SOCKS5 proxies or custom TLS roots)? Continue to [Proxy Support](/relega/docs/proxy/) or [Client & Transports](/relega/docs/client/).
