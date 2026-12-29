# Embedded Telegram Webhook (`relega-webhook-example`)

[Project](../../README.md) · [Examples](../README.md) · [Telegram Guide (Ack Boundary)](https://bondiano.github.io/relega/docs/telegram-guide/#ack) · [Operations Guide](https://bondiano.github.io/relega/docs/operations/)

Demonstrates embedding a Relega Telegram webhook inside an existing Axum 0.8 HTTP application alongside application-owned routes (`/status`) and a structured JSON health probe (`/healthz`).

## Architecture and Modules

- **Application entry point (`src/main.rs`):**
  - **Declarative Relega `Router`:** Routes incoming text updates with typed `Text`, `State<CounterSession>`, `Res<WebhookResponder<_>>`, `UpdateId`, and `Option<ChatTarget>` extractors.
  - **Pre-wired `WebhookReplyHub`:** Constructs [`WebhookReplyHub`](../../crates/tokio/src/webhook.rs) before `Registry::start()` and passes it to `WebhookConfig::reply_hub` so handlers bind cleanly without deferred initialization.
  - **Explicit in-memory ack boundary:** Opts into `AckBoundary::InMemory { allow_webhook_reply: true }` so handlers can return a fire-and-forget Bot API JSON payload (`WebhookResponder::send_text_fire_and_forget`) directly in the HTTP 200 webhook response body.
  - **Router composition:** Merges [`relega::axum::webhook_router`](../../crates/axum/src/lib.rs) into an existing Axum `Router` while keeping application routes (`/status`) untouched.
  - **Health probe and graceful drain:** Serves JSON health status on `/healthz` (`200` healthy / `503` draining or unavailable) and drains active actors on `SIGINT` before process exit.

## Guarantees and Failure Boundaries

- **Secret token authentication:** Incoming `POST /telegram/webhook` requests are validated against `X-Telegram-Bot-Api-Secret-Token` before reaching actor dispatch.
- **In-memory acknowledgment semantics:** Under `AckBoundary::InMemory`, HTTP 200 acknowledges admission to the in-memory actor registry rather than durable disk persistence; a process crash drops in-memory `CounterSession` counts. See the [acknowledgment boundary guide](https://bondiano.github.io/relega/docs/telegram-guide/#ack) for durable webhook admission options.
- **Offline binary behavior:** Running `cargo run` uses `LocalDemoApi` (no live Bot API token required) and binds to `BIND_ADDR` (default `127.0.0.1:8080`). Optional env vars: `WEBHOOK_PUBLIC_URL`, `WEBHOOK_SECRET`.

## Run and Test

```sh
# Integration test exercising /status, /healthz, and inline webhook reply JSON
cargo test --locked -p relega-webhook-example

# Run local HTTP server
cargo run --locked -p relega-webhook-example
```
