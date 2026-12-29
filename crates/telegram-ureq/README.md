# relega-telegram-ureq

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Runtime](https://img.shields.io/badge/sync-zero--Tokio%20ureq-0f766e)](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Blocking synchronous Telegram Bot API 10.5 transport for [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) — built for CLIs, cron scripts, and dedicated worker threads with zero Tokio, reqwest, or Hyper dependencies.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/telegram-ureq.png" alt="relega-telegram-ureq — compact single-coil cosmic electrical relay launching one paper plane along a direct linear cyan beam" width="220" />
  <br />
  <sub><em><code>relega-telegram-ureq</code> — zero-Tokio blocking synchronous HTTP transport for CLIs, scripts, and worker threads.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-telegram-ureq">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#configuration--limits">Configuration &amp; limits</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-telegram-ureq?

Notifying an ops channel from a CLI, release hook, or synchronous background job should not require spinning up an async executor or compiling Hyper and Tokio.

`relega-telegram-ureq` keeps blocking Bot API access small, direct, and predictable:

- **Zero async runtime in the dependency tree.** Verified by `cargo relega graph` to contain no `tokio`, `hyper`, `reqwest`, `axum`, or bot-actor runtime crates — and spawns no hidden thread pool.
- **Full Bot API 10.5 parity over `execute_sync`.** Shares the exact request builders, JSON/multipart validation, bounded downloads, and [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) security rules as `relega-telegram-reqwest`.
- **Safe system-TLS defaults.** Uses native TLS with system root certificates, disables proxy auto-detection and redirects, shares one `ureq::Agent` pool across clones and `with_token`, and redacts tokens from adapter errors.
- **Composable with the facade.** On `relega`, use `default-features = false, features = ["ureq"]` (exposed as `telegram_sync`, `SyncTelegram`, `UreqTransport`, `UreqError`), or enable both `reqwest` and `ureq` side by side.

Choose `relega-telegram-ureq` for synchronous scripts, CLIs, and dedicated blocking threads; for async Tokio bots or automatic long-polling loops, use [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md) with [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md).

## It provides

- **One-line constructor & builder** ([`src/lib.rs`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/src/lib.rs)) — `telegram(token) -> Result<Telegram, TransportError>`, `UreqTransport::builder(token)` (`base_url`, `environment`, `connect_timeout`, `timeout`, `max_response_bytes`, `build()`), and `with_token` pool reuse
- **Synchronous `SyncTransport` & `SyncFileDownload` impls** — `execute_sync(...)` for all 194 Bot API requests, memory/path/reader multipart uploads, and `download_reader_sync` / `download_bytes_sync` / `download_to_file_sync`
- **Re-exported client types** — `relega_telegram_ureq::client` and `relega_telegram_ureq::{TelegramEnvironment, TransportError}`

## Quick start

Standalone with a single dependency:

```toml
[dependencies]
relega-telegram-ureq = { path = "../relega/crates/telegram-ureq" }
```

```rust
use relega_telegram_ureq::{client::requests::GetMe, telegram};
use std::{env, error::Error};

fn main() -> Result<(), Box<dyn Error>> {
    let api = telegram(env::var("BOT_TOKEN")?)?;
    let me = api.execute_sync(GetMe::new())?;
    println!("{}", me.first_name);
    Ok(())
}
```

Or through the [`relega`](https://github.com/bondiano/relega/blob/main/README.md) facade excluding `reqwest` and Tokio:

```toml
[dependencies]
relega = { path = "../relega", default-features = false, features = ["ureq"] }
```

```rust
use relega::{telegram_sync, client::{InputFile, requests::SendPhoto}};

let api = telegram_sync(token)?;
let sent = api.execute_sync(SendPhoto::new(42, InputFile::bytes("cat.jpg", bytes)))?;
```

## Architecture

`relega-telegram-ureq` executes every request synchronously on the calling thread through `ureq::Agent` while reusing the exact [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) validation, deadline, and response-cap logic.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/20-http-transport-adapters.svg" alt="relega-telegram-ureq sync transport sitting between relega-telegram-client and relega-telegram-http policy checks" width="520" />
  <br />
  <sub><em>Synchronous <code>ureq</code> adapter wired to <code>relega-telegram-client</code> and shared <code>relega-telegram-http</code> rules (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/20-http-transport-adapters.d2">D2 source</a>).</em></sub>
</p>

```text
Calling thread (no async runtime)
└── Telegram = Client<UreqTransport>
    └── api.execute_sync(req)
        ├── relega-telegram-http::Endpoint::request (HTTPS/loopback, Test DC, poll deadline)
        ├── ureq::Agent (native-tls system roots, no redirects, no proxy auto-detect)
        └── Bounded body read (<= 16 MiB) -> relega-telegram-http::response -> ClientError / Result
```

## Configuration & limits

```rust
use relega_telegram_ureq::{Telegram, UreqTransport, client::requests::GetUpdates};
use std::time::Duration;

let transport = UreqTransport::builder(token)
    .base_url("https://bots.example.org/telegram/")
    .connect_timeout(Duration::from_secs(3))
    .timeout(Duration::from_secs(65))
    .build()?;
let api = Telegram::new(transport);
let batch = api.execute_sync(GetUpdates::new().timeout(60))?;
```

- **Polling scope:** one `GetUpdates` call fetches one batch; the caller manages the offset. Automatic polling in [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) requires an async `Execute<GetUpdates>`.
- **TLS & pooling:** cloned clients share one `ureq::Agent` configured with [native TLS and system root certificates](https://docs.rs/ureq/3.6.0/ureq/tls/enum.RootCerts.html) (Linux builds require OpenSSL development headers). Proxy auto-detection and redirects are disabled.
- **Shared HTTP checks & downloads:** base URL, timeouts, and the 16 MiB response cap follow [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md). For downloads, `download_reader_sync(file_id, DownloadOptions::default())` streams bounded chunks (see [the file API](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#files-albums-and-downloads) for memory and disk helpers).
- **Single-attempt & threading rules:** `execute_sync` sends once. Keep blocking calls off Tokio executor threads; if adding [synchronous retries](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#retry), account for `Outcome::Unknown` after a disconnect on `sendMessage`.
- **Logging caution:** adapter errors redact the URL and token, but `TRACE` logging inside [`ureq`](https://docs.rs/ureq/3.6.0/ureq/#log-levels) can emit tokenized paths and payloads — disable low-level HTTP tracing in production bots.

## Features & boundaries

- **Features:** none (`std`, `ureq` with `native-tls-no-default` and `multipart`).
- **Boundaries (`cargo relega graph`):** verified standalone and under `relega --no-default-features --features ureq` to exclude `relega-telegram-reqwest`, `reqwest`, `hyper`, `axum`, `relega-axum`, `relega-tokio`, and `tokio`.

## Verification

```sh
cargo relega test http
cargo test --locked -p relega-telegram-ureq
# Live getMe check (requires BOT_TOKEN; does not modify webhooks or send messages):
cargo run --locked -p relega-telegram-ureq --example get_me
```

Key tests: [loopback HTTP & disconnects](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/tests/http.rs) · [multipart & bounded downloads](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/tests/files_http.rs) · [get_me example](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/examples/get_me.rs).

## Related crates & docs

- [Client & Transports Guide](https://github.com/bondiano/relega/blob/main/docs/client.md) · [HTTP Transports ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/http-transports.md) · [Custom Transports](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#choosing-an-execution-mode)
- Sibling crates: [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) · [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) · [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
