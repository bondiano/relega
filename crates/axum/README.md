# `relega-axum`

[Project](../../README.md) · [Telegram Guide](../../docs/telegram-guide.md#ack) · [Operations Guide](../../docs/operations.md#2-webhook-mode-relega-axum)

Thin Axum 0.8 HTTP adapter for Relega's framework-agnostic Telegram webhook core ([`relega-tokio::webhook`](../tokio/src/webhook.rs)).

## Key entry points

- [`webhook_router`](src/lib.rs): builds an `axum::Router` mounting `POST {webhook.path()}` and `GET {webhook.health_path()}` so you can `.merge(...)` it into an existing application router without hijacking unrelated endpoints.
- [`handle_webhook_request`](src/lib.rs): processes a single raw `axum::extract::Request` against a `WebhookHandle` for embedding inside custom Axum handlers or Tower services.

## Usage

```rust
use axum::{Router, routing::get};

let app = Router::new()
    .route("/ping", get(|| async { "pong" }))
    .merge(relega_axum::webhook_router(webhook));
```

## Security & streaming guarantees

- **Zero-byte `401` rejection:** verifies `X-Telegram-Bot-Api-Secret-Token` in constant time before polling a single frame from the incoming HTTP body stream.
- **Streaming `413` enforcement:** enforces [`WebhookHandle::max_body_bytes`](../tokio/src/webhook.rs) both on declared `Content-Length` and incrementally while reading chunks, even when `Content-Length` is omitted (chunked transfer encoding).
- **Structured telemetry:** emits `RuntimeEvent::WebhookOutcome` for early HTTP rejections (`401`, `413`, `400`) as well as admitted and duplicate updates.

## Boundaries

- Depends only on `axum`, `http`, `http-body-util`, `relega-client`, `relega-core`, and `relega-tokio`; admission, deduplication, and webhook-reply orchestration live in `relega-tokio`.

## Verification

```sh
cargo test --locked -p relega-axum
cargo test --locked -p relega-webhook-example
cargo test --locked -p relega-sqlite --test webhook_durable
```
