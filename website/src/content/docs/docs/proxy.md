---
title: "Proxy Support"
description: "Route Relega Telegram traffic through HTTP, HTTPS, or SOCKS5 proxies, configure custom TLS root certificates, or connect to a self-hosted Local Bot API Server."
sidebar:
  label: "Proxy Support"
---

When deploying behind corporate firewalls, egress gateways, or regions with restricted access to `api.telegram.org`, configure a proxy or custom endpoint directly on [`ReqwestTransport::builder`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/src/builder.rs).

## HTTP & HTTPS Proxies (`ReqwestTransport`)

`ReqwestTransport::builder(token).build_with(http)` accepts a configured `reqwest::ClientBuilder` while preserving Relega's security invariants (no redirects, no `Referer`, no verbose wire logging that could expose the bot token, and `retry::never()` so `RetryPolicy` owns retries):

Use the dependencies shown in the SOCKS5 section below. The HTTP example also reads `PROXY_PASSWORD`. Set `BOT_TOKEN`. Run each setup snippet inside a function returning `Result<(), Box<dyn std::error::Error + Send + Sync>>` and finish with `Ok(())`.

```rust
use std::time::Duration;
use relega::telegram::{ReqwestTransport, Telegram};

let proxy = reqwest::Proxy::all("http://proxy.internal:8080")?
    .basic_auth("bot-egress", &std::env::var("PROXY_PASSWORD")?);

let http = reqwest::Client::builder()
    .tls_backend_native()
    .proxy(proxy);

let transport = ReqwestTransport::builder(std::env::var("BOT_TOKEN")?)
    .connect_timeout(Duration::from_secs(10))
    .timeout(Duration::from_secs(45)) // must exceed getUpdates poll timeout + 5s
    .build_with(http)?;

let api = Telegram::new(transport);
```

Cloning `api` (or creating sibling bot clients via `api.transport().with_token(other_token)?`) reuses the same proxied HTTP connection pool.

## SOCKS5 Proxies

`reqwest` supports `socks5://` and `socks5h://` (remote DNS resolution through the proxy) when the `socks` feature is enabled in your application's `Cargo.toml`:

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git" }
reqwest = { version = "0.13", default-features = false, features = ["native-tls", "socks"] }
```

Then pass `reqwest::Proxy::all("socks5h://127.0.0.1:1080")` into `build_with`:

```rust
use relega::telegram::{ReqwestTransport, Telegram};

let token = std::env::var("BOT_TOKEN")?;
let proxy = reqwest::Proxy::all("socks5h://127.0.0.1:1080")?;
let transport = ReqwestTransport::builder(token)
    .build_with(reqwest::Client::builder().tls_backend_native().proxy(proxy))?;
let api = Telegram::new(transport);
```

Use `socks5h://` rather than `socks5://` whenever local DNS is blocked or censored so `api.telegram.org` is resolved by the proxy host.

## Bypassing System / Environment Proxies

By default `reqwest::Client::builder()` respects `HTTPS_PROXY` / `ALL_PROXY` environment variables. To explicitly ignore ambient environment proxies (for example when connecting to a loopback mock server or sidecar), call `.no_proxy()`:

```rust
use relega::telegram::ReqwestTransport;

let token = std::env::var("BOT_TOKEN")?;
let transport = ReqwestTransport::builder(token)
    .build_with(reqwest::Client::builder().tls_backend_native().no_proxy())?;
```

## Custom TLS Roots & Local Bot API Server

### Corporate TLS Inspection / Private CA

If your egress proxy terminates TLS with a private root CA, install the certificate on the `reqwest::ClientBuilder`:

```rust
use relega::telegram::ReqwestTransport;

let token = std::env::var("BOT_TOKEN")?;
let pem = std::fs::read("/etc/ssl/certs/corp-root.pem")?;
let cert = reqwest::Certificate::from_pem(&pem)?;

let transport = ReqwestTransport::builder(token)
    .build_with(
        reqwest::Client::builder()
            .tls_backend_native()
            .tls_certs_merge([cert])
            .proxy(reqwest::Proxy::all("http://proxy.internal:8080")?),
    )?;
```

### Self-Hosted Local Bot API Server

Instead of tunneling through a proxy, you can also run Telegram's official Local Bot API Server (which removes the 20 MiB download / 50 MiB upload limit and supports local file paths) and point Relega at it:

```rust
use relega::telegram::{ReqwestTransport, Telegram};

let token = std::env::var("BOT_TOKEN")?;
let transport = ReqwestTransport::builder(token)
    .base_url("http://127.0.0.1:8081")
    .build()?;
let api = Telegram::new(transport);
```

`relega-telegram-http` enforces strict endpoint validation: **plain `http://` is permitted only on loopback** (`127.0.0.1`, `localhost`, `[::1]`). Any remote `base_url` must use `https://` and must not embed userinfo, query strings, or fragments.

## Timeouts & Long Polling Through Proxies

- **Deadline margin:** `ReqwestTransport` enforces a hard deadline of `max(30s, poll_timeout + 5s)`. When configuring an explicit `.timeout(...)`, ensure it exceeds your `getUpdates` timeout by at least 5 seconds (for example `timeout(Duration::from_secs(40))` for a 30-second poll), otherwise `getUpdates` fails immediately with `TransportError::PollTimeout`.
- **Proxy idle timeouts:** if your corporate proxy drops idle TCP connections after 60 seconds, set a shorter `getUpdates` poll timeout (such as `25s`) so long-polling requests always finish well before the proxy's idle cutoff.

## Note on Blocking `UreqTransport`

[`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) deliberately disables automatic proxy discovery (`.proxy(None)`) and redirects for predictable CLI behavior. If you need proxying in an async bot, use `ReqwestTransport::builder(token).build_with(...)`; if you need a custom synchronous proxy stack, implement [`relega_telegram_client::SyncTransport`](/relega/docs/client/) directly.
