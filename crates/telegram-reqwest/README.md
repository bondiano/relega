# relega-telegram-reqwest

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Runtime](https://img.shields.io/badge/async-Tokio%20%2B%20reqwest-26A5E4)](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Pooled asynchronous Tokio HTTP transport for [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) — ready to use standalone or enabled by default on the [`relega`](https://github.com/bondiano/relega/blob/main/README.md) facade.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/telegram-reqwest.png" alt="relega-telegram-reqwest — twin-coil cosmic electrical relay launching a white-and-cobalt paper plane along parallel cyan-magenta async streams" width="220" />
  <br />
  <sub><em><code>relega-telegram-reqwest</code> — pooled asynchronous Tokio HTTP transport with bounded streaming uploads and downloads.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-telegram-reqwest">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#networking--limits">Networking &amp; limits</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-telegram-reqwest?

Wiring raw `reqwest` calls against Telegram leaves teams re-implementing token redaction, multipart `attach://` streaming, chunked response caps, `getUpdates` deadline margins, and safe multi-bot pool sharing.

`relega-telegram-reqwest` pairs `reqwest` 0.13 with [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) under four guarantees:

- **Shared pool per bot — and across multi-bot tokens.** Cloned `Telegram` (`Client<ReqwestTransport>`) handles share one connection pool; `with_token(...)` reuses the underlying HTTP pool across multiple bots.
- **No silent redirects, retries, or token leaks.** Disables HTTP redirects, automatic request replay, and verbose wire logging by default; lost `sendMessage` responses report `Outcome::Unknown` rather than silently duplicating messages.
- **Bounded memory for responses, uploads & downloads.** Enforces a 16 MiB default cap on method responses (even without `Content-Length`), streams memory/path/`ByteStream` multipart uploads, and implements `FileDownload` with bounded chunk buffers and temp-file cleanup.
- **Works standalone without the rest of the framework.** Depend solely on `relega-telegram-reqwest` + `tokio` when you only want an async Telegram Bot API 10.5 client.

Use `relega-telegram-reqwest` for async Tokio bots and services; for blocking CLIs or scripts with zero Tokio dependency, use [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md).

## It provides

- **One-line constructor & builder** ([`src/lib.rs`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/src/lib.rs)) — `telegram(token) -> Result<Telegram, TransportError>`, `ReqwestTransport::builder(token)` (`base_url`, `environment`, `connect_timeout`, `timeout`, `max_response_bytes`, `build()`, `build_with(reqwest::ClientBuilder)`), and `with_token` pool reuse
- **Async `Transport` & `FileDownload` impls** — JSON POST, direct & attached multipart uploads (`bytes`, `path`, `ByteStream`), Test DC routing, and streaming downloads (`download_stream`, `download_bytes`, `download_to_file`)
- **Re-exported client ergonomics** — `relega_telegram_reqwest::client` (requests, models, `Execute`, retry policies, middleware) and `relega_telegram_reqwest::{TelegramEnvironment, TransportError}`

## Quick start

In an adjacent project outside this workspace, two dependencies are enough:

```toml
[dependencies]
relega-telegram-reqwest = { path = "../relega/crates/telegram-reqwest" }
tokio = { version = "1", features = ["macros", "rt"] }
```

```rust
use relega_telegram_reqwest::{client::{Execute, requests::SendMessage}, telegram};
use std::{env, error::Error};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let api = telegram(env::var("BOT_TOKEN")?)?;
    let chat_id = env::var("CHAT_ID")?.parse::<i64>()?;
    let message = api.execute(SendMessage::new(chat_id, "Hello!")).await?;
    println!("Sent message {}", message.message_id);
    Ok(())
}
```

Create `Telegram` (`Client<ReqwestTransport>`) once per bot and clone it across tasks to share the connection pool. When using the `relega` facade (where `reqwest` is enabled by default), replace `relega_telegram_reqwest` with `relega` in imports.

## Architecture

`relega-telegram-reqwest` implements `relega_telegram_client::Transport` and `FileDownload` over `reqwest::Client`, enforcing every shared URL, Test DC, deadline, and error-classification rule through `relega-telegram-http`.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/20-http-transport-adapters.svg" alt="relega-telegram-reqwest async transport sitting between relega-telegram-client and relega-telegram-http policy checks" width="520" />
  <br />
  <sub><em>Async <code>reqwest</code> adapter wired to <code>relega-telegram-client</code> and shared <code>relega-telegram-http</code> validation (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/20-http-transport-adapters.d2">D2 source</a>).</em></sub>
</p>

```text
Telegram = Client<ReqwestTransport>
└── api.execute(req).await
    ├── relega-telegram-http::Endpoint::request (HTTPS/loopback, Test DC, poll deadline)
    ├── reqwest::Client (native-tls pool, no redirects, no hidden retries)
    └── Bounded body read (<= 16 MiB) -> relega-telegram-http::response -> ClientError / Result
```

## Networking & limits

```rust
use relega_telegram_reqwest::{ReqwestTransport, Telegram, client::{Execute, requests::GetUpdates}};
use std::time::Duration;

let transport = ReqwestTransport::builder(token)
    .base_url("https://bots.example.org/telegram/")
    .connect_timeout(Duration::from_secs(3))
    .timeout(Duration::from_secs(65))
    .build()?;
let api = Telegram::new(transport);
let updates = api.execute(GetUpdates::new().timeout(60)).await?;
```

- **Base URL & tokens:** defaults to `https://api.telegram.org`. Per [Bot API rules](https://core.telegram.org/bots/api#making-requests), the token appears in the request path; pass only a trusted base URL (plain HTTP is allowed only on loopback) and disable full-path access logs on self-hosted servers.
- **Timeouts & cancellation:** connect timeout defaults to 10 s; total request timeout including body read defaults to 30 s. For long-polling `getUpdates`, the deadline grows automatically to `timeout + 5s`; an explicit timeout below that fails before sending with `PollTimeout`. Dropping the future cancels the wait.
- **Body limits & uploads:** method responses cap at 16 MiB (override with `max_response_bytes`), including chunked responses without `Content-Length`. Uploads support memory buffers, disk paths, and streaming `ByteStream` sources; `FileDownload` streams chunks with temp-file cleanup ([file API](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#files-albums-and-downloads)).
- **Custom TLS / proxy:** pass a configured [`reqwest::ClientBuilder`](https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html) to `.build_with(http)`. Account for long-polling waits if setting a custom `read_timeout`.
- **TLS & Tokio drivers:** uses `native-tls` (Linux requires OpenSSL development headers). On manually constructed Tokio runtimes, enable both timer and I/O drivers via `enable_all()`. Calling outside a Tokio runtime returns `TransportError::MissingRuntime` (context detection does not inspect whether both drivers are enabled).
- **Error mapping & swapping:** HTTP 400/429 with a Telegram JSON body yields `ClientError::Telegram` with `parameters`; gateway HTML 502 yields `ClientError::Transport { cause: TransportError::Status(502), .. }`. Lost `sendMessage` responses report `Outcome::Unknown`; configure retries explicitly via [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#retry). Handlers depending only on `A: Execute<SendMessage>` can swap transports without source changes.

## Features & boundaries

- **Features:** none (`std`, `tokio`, `reqwest` with `native-tls` and `multipart`).
- **Boundaries (`cargo relega graph`):** depends on `relega-telegram-client`, `relega-telegram-http`, `reqwest`, and `tokio`; never pulls in `relega-core`, `relega-tokio`, `axum`, or database drivers.

## Verification

```sh
cargo relega test http
cargo test --locked -p relega-telegram-reqwest
# Live send example (requires BOT_TOKEN and CHAT_ID):
cargo run --locked -p relega-telegram-reqwest --example send_message
```

Key tests: [loopback HTTP & disconnect semantics](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/tests/http.rs) · [multipart & downloads](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/tests/files_http.rs) · [send example](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/examples/send_message.rs).

## Related crates & docs

- [Client & Transports Guide](https://github.com/bondiano/relega/blob/main/docs/client.md) · [Architecture (HTTP & Runtime)](https://github.com/bondiano/relega/blob/main/docs/architecture.md#http-and-runtime) · [HTTP Transports ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/http-transports.md)
- Sibling crates: [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) · [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) · [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
