# relega-axum

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Framework](https://img.shields.io/badge/Axum-0.8-26A5E4)](https://github.com/bondiano/relega/blob/main/crates/axum/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Thin Axum 0.8 edge adapter for Relega — providing constant-time single- and multi-bot Telegram webhooks (`feature = "telegram"`, default) and zero-Telegram realtime WebSocket actor rooms (`feature = "ws"`).

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/axum.png" alt="relega-axum — cosmic electrical relay gatehouse guarding a hexagonal shield prism splitting a lightning beam into webhook and WebSocket lanes" width="220" />
  <br />
  <sub><em><code>relega-axum</code> — thin Axum 0.8 edge adapter for constant-time Telegram webhooks and WebSocket realtime actors.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-axum">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#telegram-webhooks-feature--telegram">Telegram webhooks</a> ·
  <a href="#websocket-actors-feature--ws">WebSocket actors</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a>
</p>

## Why relega-axum?

Webhook handlers and WebSocket servers often leak secrets through timing differences, buffer unbounded chunked bodies into RAM before checking limits, trust spoofable `X-Forwarded-For` headers, or drop WebSocket frames while replaying backlog.

`relega-axum` hardens the HTTP/WebSocket edge while keeping every domain rule inside [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md):

- **Zero-byte `401` secret rejection.** Verifies `X-Telegram-Bot-Api-Secret-Token` in constant time before polling a single frame from the incoming HTTP body stream.
- **Incremental `413` body-size enforcement.** Caps [`WebhookHandle::max_body_bytes`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/webhook.rs) both on declared `Content-Length` and frame-by-frame during streaming, even on chunked requests without `Content-Length`.
- **Spoof-proof Telegram CIDR filtering.** Opt-in `WebhookIpFilter::TelegramDirect` inspects TCP `ConnectInfo<SocketAddr>` against `149.154.160.0/20` and `91.108.4.0/22` (including IPv4-mapped IPv6) and never trusts `X-Forwarded-For`; behind a reverse proxy, use `TelegramTrustedProxy` with an explicit extractor.
- **Zero-Telegram WebSocket actors (`feature = "ws"`).** Two-phase socket writer drains `InitialFrames` before live frames with `dedup_cursor` deduplication, enforces per-peer write timeouts and `CloseReason::SlowConsumer` (`4008`), checks localhost `Origin` against CSRF, and cleans up subscriptions via RAII.

Use `relega-axum` directly or via `relega` with `features = ["axum"]`; for non-Telegram WebSocket apps, enable `default-features = false, features = ["ws"]`.

## It provides

- **Telegram webhook routers (`feature = "telegram"`, default)** ([`src/telegram_webhook.rs`](https://github.com/bondiano/relega/blob/main/crates/axum/src/telegram_webhook.rs)) — `webhook_router`, `webhook_router_with_config`, `multi_bot_webhook_router`, `multi_bot_webhook_router_with_config`, `handle_webhook_request`, `handle_webhook_request_with_config`, `handle_multi_bot_webhook_request_with_config`, `WebhookRouterConfig`, `WebhookIpFilter`, `TrustedProxyIpExtractor`, `is_telegram_webhook_ip`
- **Realtime WebSocket & ops endpoints (`feature = "ws"`)** ([`src/ws.rs`](https://github.com/bondiano/relega/blob/main/crates/axum/src/ws.rs)) — `serve_topic_ws`, `WsConfig`, `WsOut<Frame>`, `InitialFrames<Frame>`, `verify_localhost_origin`, `health_router` (`GET /healthz`), `inspector_router` (`GET /debug/actors`), `json_response`

## Quick start

### Embedding a Telegram webhook in an existing Axum app

```toml
[dependencies]
relega-axum = { path = "../relega/crates/axum" }
axum = "0.8"
```

```rust
use axum::{Router, routing::get};
use relega_axum::{WebhookRouterConfig, webhook_router_with_config};

let app = Router::new()
    .route("/ping", get(|| async { "pong" }))
    .merge(webhook_router_with_config(
        webhook_handle,
        WebhookRouterConfig::telegram_ips_direct(),
    ));
```

### Zero-Telegram WebSocket server (`feature = "ws"`)

```toml
[dependencies]
relega-axum = { path = "../relega/crates/axum", default-features = false, features = ["ws"] }
```

See [`examples/webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md) for a full authenticated multi-user WebSocket app wired to `relega_axum::ws::serve_topic_ws`.

## Architecture

Incoming Telegram HTTPS requests pass reverse-proxy TLS and `relega-axum`'s zero-byte edge guards before entering `WebhookHandle` in `relega-tokio` (with either `AckBoundary::InMemory` or `AckBoundary::Logged`).

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/16-webhook-operations.svg" alt="Webhook edge guards, /healthz readiness, and AckBoundary::InMemory vs Logged admission" width="520" />
  <br />
  <sub><em>Webhook edge guards, readiness probes, and admission boundaries (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/16-webhook-operations.d2">D2 source</a> · see also <a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/06-webrooms-recovery-flow.svg">WebRooms WebSocket recovery flow</a>).</em></sub>
</p>

```text
Telegram POST {path} (or /{base_path}/{bot_id})
└── relega-axum edge guards
    ├── 1. Optional CIDR filter (149.154.160.0/20, 91.108.4.0/22) -> 403
    ├── 2. Constant-time X-Telegram-Bot-Api-Secret-Token (0 body bytes read) -> 401
    ├── 3. Streaming body read <= max_body_bytes (Content-Length & chunked) -> 413 / 400
    └── 4. relega-tokio::WebhookHandle -> 200 (admitted/dup) | 503 (overloaded/draining)
```

## Telegram webhooks (`feature = "telegram"`)

- **Routes:** `webhook_router` mounts `POST {webhook.path()}` and `GET {webhook.health_path()}`; `multi_bot_webhook_router` mounts `POST {base_path}/{bot_id}` (`404` on unknown bot ID) and `GET {health_path}` for a shared [`MultiBotWebhook`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/multibot.rs).
- **Custom handlers:** call `handle_webhook_request` / `handle_webhook_request_with_config` to run the exact edge-guard pipeline inside custom Axum handlers or Tower services.
- **Telemetry:** emits `RuntimeEvent::WebhookOutcome` for early HTTP rejections (`401`, `413`, `400`) as well as admitted and duplicate updates.

## WebSocket actors (`feature = "ws"`)

- **CSRF guard:** `verify_localhost_origin(&headers, port)` rejects cross-site browser `Origin` headers outside `http://127.0.0.1:{port}` and `http://localhost:{port}` with `403`.
- **Two-phase cursor-safe delivery:** `serve_topic_ws` runs an `attach` callback returning `InitialFrames { frames, dedup_cursor }`. Phase 1 flushes backlog directly to the socket without overflowing the live channel; Phase 2 streams from a bounded `mpsc` channel (`outgoing_queue_capacity = 32`), skips frames with `cursor <= dedup_cursor`, enforces `write_timeout = 5s` (evicting slow peers with `CloseReason::SlowConsumer` `4008`), handles shutdown via `CloseReason::Shutdown` (`close_flush_timeout = 250ms`), and removes the subscriber on drop via RAII.
- **Ops helpers:** `health_router` exposes `GET /healthz` and `inspector_router` exposes `GET /debug/actors` against any `relega-tokio::ActorSystem`.

## Features & boundaries

| Feature | Default | Enables |
| --- | --- | --- |
| `telegram` | yes | Single- and multi-bot Telegram webhook routers, CIDR filters, secret verification (`relega-telegram-client`, `http-body-util`) |
| `ws` | no | Transport-agnostic `ws` module (`axum/ws`, `futures-util`, `serde`, `serde_json`, `relega-tokio/serde`) |

[`cargo relega graph`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) keeps HTTP client libraries (`reqwest`, `ureq`) and SQLite out of `relega-axum`, and verifies that `default-features = false, features = ["ws"]` pulls zero Telegram dependencies. Admission, deduplication, and webhook-reply orchestration stay in `relega-tokio`.

## Verification

```sh
cargo test --locked -p relega-axum
cargo test --locked -p relega-axum --no-default-features --features ws
cargo test --locked -p relega-webhook-example
cargo test --locked -p relega-sqlite --test webhook_durable
```

Key suites: [webhook edge & CIDR tests](https://github.com/bondiano/relega/blob/main/crates/axum/tests/webhook.rs) · [multi-bot & streaming tests](https://github.com/bondiano/relega/blob/main/crates/axum/tests/wave3_axum.rs).

## Related crates & docs

- [Operations Guide (Webhook Mode)](https://github.com/bondiano/relega/blob/main/docs/operations.md#2-webhook-mode-relega-axum) · [Telegram Guide (Ack Boundary)](https://github.com/bondiano/relega/blob/main/docs/telegram-guide.md#ack) · [Webhook Example](https://github.com/bondiano/relega/blob/main/examples/webhook/README.md) · [WebRooms Example](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md)
- Sibling crates: [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) · [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) · [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
