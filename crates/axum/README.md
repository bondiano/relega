# `relega-axum`

Thin Axum 0.8 HTTP adapter for Relega's framework-agnostic Telegram webhook core ([`relega-tokio::webhook`](../tokio/src/webhook.rs), [`R4`](../../docs/roadmap/runtime.md#r4)).

## Features & Guarantees

- **Zero-byte `401` rejection:** verifies `X-Telegram-Bot-Api-Secret-Token` in constant time before polling a single frame from the incoming HTTP body stream.
- **Streaming `413` enforcement:** enforces [`WebhookHandle::max_body_bytes`](../tokio/src/webhook.rs) incrementally while reading chunks, even when `Content-Length` is omitted (chunked transfer encoding).
- **Composable router:** [`webhook_router`](src/lib.rs) mounts `POST {webhook.path()}` and `GET {webhook.health_path()}` so you can `.merge(...)` it into an existing Axum `Router` without hijacking unrelated endpoints.
- **Structured telemetry:** emits `RuntimeEvent::WebhookOutcome` for early HTTP rejections (`401`, `413`, `400`) as well as admitted and duplicate updates.

## Verification

```sh
cargo test --locked -p relega-axum
cargo test --locked -p relega-webhook-example
cargo test --locked -p relega-sqlite --test r4_webhook_durable
```
