# Example 09: Embedded Telegram Webhook (`relega-webhook-example`)

Demonstrates embedding a Relega Telegram webhook ([`R4`](../../docs/roadmap/runtime.md#r4)) inside an existing Axum 0.8 HTTP application alongside application-owned routes (`/status`) and an [`R3`](../../docs/roadmap/runtime.md#r3) health probe (`/healthz`).

## What It Shows

- Pre-constructing [`WebhookReplyHub`](../../crates/tokio/src/webhook.rs) before `Registry::start()` and passing it to [`WebhookConfig::reply_hub`](../../crates/tokio/src/webhook.rs) so handlers bind cleanly without deferred initialization.
- Explicitly opting into `AckBoundary::InMemory { allow_webhook_reply: true }` for fire-and-forget webhook replies (`WebhookResponder::send_text_fire_and_forget`).
- Merging [`relega::axum::webhook_router`](../../crates/axum/src/lib.rs) into an existing Axum `Router` while keeping application routes untouched.
- Graceful shutdown on `SIGINT` draining active actors before process exit.

## Run & Test

```sh
cargo test --locked -p relega-webhook-example
cargo run --locked -p relega-webhook-example
```
