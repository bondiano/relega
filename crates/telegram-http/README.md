# relega-telegram-http

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![IO](https://img.shields.io/badge/network%20I%2FO-none-0f766e)](https://github.com/bondiano/relega/blob/main/crates/telegram-http/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Shared, I/O-free HTTP policy layer for [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md) and [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) — owning URL and token validation, Test DC routing, polling deadlines, multipart safety, response caps, and credential-redacted error classification.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/telegram-http.png" alt="relega-telegram-http — twin cosmic electrical relay coils bridged by a glowing hexagonal shield and precision voltage gauge" width="220" />
  <br />
  <sub><em><code>relega-telegram-http</code> — shared URL validation, Test DC routing, deadlines, and secret redaction for every HTTP transport.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-telegram-http">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#policy-rules">Policy rules</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-telegram-http?

Async (`reqwest`) and blocking (`ureq`) HTTP adapters face the exact same security and protocol pitfalls: leaking bot tokens into URLs or error logs, permitting SSRF or path traversal in file downloads, miscalculating `getUpdates` long-poll deadlines, or silently dropping Telegram's JSON `ok: false` error envelopes on HTTP 4xx/5xx responses.

`relega-telegram-http` centralizes every HTTP invariant in one zero-I/O crate so both adapters behave identically:

- **One security boundary for tokens & URLs.** Validates `<bot_id>:<secret>` syntax, requires `https://` (allowing plain `http://` only on `localhost` / loopback), rejects credentials/queries/fragments in `base_url`, blocks `..` traversal in file paths, and redacts secrets from `Debug` and `TransportError`.
- **Automatic long-poll deadline math.** Computes `max(30s, getUpdates.timeout + 5s)` and rejects an explicit timeout below that margin upfront with `TransportError::PollTimeout`.
- **Consistent Telegram error preservation.** Passes Telegram's `{"ok": false, ...}` JSON bodies through to `relega-telegram-client` even on HTTP 4xx/5xx, returning `TransportError::Status(u16)` only for non-Telegram gateway/proxy failures.
- **Honest transient classification without hidden retries.** `TransportError::is_transient()` and `error_kind()` separate network/timeout/408/429/5xx failures from permanent errors, leaving retry policy decisions exclusively to [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#retry).

Applications normally depend on [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md) or [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) rather than `relega-telegram-http` directly; for custom non-HTTP transports, [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) alone is enough.

## It provides

- **Configuration & endpoints** ([`src/lib.rs`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/src/lib.rs)) — `Config` (`base_url`, `TelegramEnvironment::{Production, Test}`, `connect_timeout = 10s`, `timeout = 30s`, `max_response_bytes = 16 MiB`), `Config::validate() -> Result<Endpoint, TransportError>`, `Endpoint::{bot_id, environment, with_token, request, file_request}`
- **Test DC routing** — inserts `/test` automatically for `TelegramEnvironment::Test` on both RPC (`/bot<token>/test/<method>`) and file download (`/file/bot<token>/test/<file_path>`) endpoints
- **Safe multipart & response handling** — `text_fields(&Multipart)` (unquoted strings, JSON arrays/objects, filename & MIME injection checks) and `response(status, body)`
- **Structured transport errors** — 16-variant `#[non_exhaustive] TransportError` (`InvalidToken`, `InvalidBaseUrl`, `InvalidMethod`, `InvalidFilePath`, `PollTimeout`, `ResponseTooLarge`, `Status`, `Connect`, `Timeout`, `Network`, `MissingRuntime`, etc.) with `is_transient()` and `error_kind()`

## Quick start

```rust
use relega_telegram_http::{Config, TelegramEnvironment};
use serde_json::json;

let endpoint = Config::new("123456:your-secret-token")
    .environment(TelegramEnvironment::Test)
    .validate()?;

let (url, deadline) = endpoint.request("getUpdates", &json!({ "timeout": 30 }))?;
assert!(deadline.as_secs() >= 35);
// `url` contains the bot token — pass only to your HTTP client and never log it.
```

## Architecture

Both HTTP transports delegate URL construction, Test DC path rewriting, deadline enforcement, multipart validation, and HTTP error classification to `relega-telegram-http` before touching sockets.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/20-http-transport-adapters.svg" alt="Shared relega-telegram-http policy layer beneath relega-telegram-reqwest and relega-telegram-ureq" width="520" />
  <br />
  <sub><em>Shared HTTP policy rules bridging <code>relega-telegram-client</code> and the concrete TLS adapters (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/20-http-transport-adapters.d2">D2 source</a>).</em></sub>
</p>

```text
relega-telegram-client (Client<T>)
├── relega-telegram-reqwest (async Tokio) ──┐
└── relega-telegram-ureq (blocking sync)  ──┴──> relega-telegram-http (Config -> Endpoint -> response/text_fields)
                                        ├── Validate token, HTTPS/loopback base_url, Test DC /test
                                        ├── Enforce poll deadline >= timeout + 5s & 16 MiB body cap
                                        └── Preserve Telegram JSON errors; classify TransportError
```

## Policy rules

| Check | Behavior |
| --- | --- |
| `Config::validate` | Validates `<bot_id>:<secret>`, timeouts, and `base_url` (HTTPS with optional prefix, or HTTP on loopback only). Rejects embedded username, password, query, and fragment |
| `Endpoint::request` | Appends a single ASCII alphanumeric method segment and computes the request deadline (`max(30s, poll_timeout + 5s)`). Returned URL carries the token and must never be logged |
| `Endpoint::file_request` | Builds a credential-bearing download URL from a relative Telegram file path. Rejects leading/trailing `/`, `\`, `.`, `..`, `?`, `#`, and control characters |
| `text_fields` | Validates part names, filenames (blocking `"`, `\`, control chars), and MIME types; passes strings unquoted and JSON-encodes arrays/objects while files remain binary parts |
| `response` | Passes Telegram's `ok: false` envelope through to `relega-telegram-client` even on HTTP 4xx/5xx; returns `TransportError::Status(u16)` for any other non-success body |

Adapters cap method responses at 16 MiB by default (including chunked transfers without `Content-Length`); file downloads use separate [stream and size limits](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#files-albums-and-downloads). Neither `relega-telegram-http` nor the HTTP adapters replay POST requests after a disconnect.

## Features & boundaries

- **Features:** none (`std`).
- **Dependencies (`cargo relega graph`):** depends only on `relega-telegram-client`, `url`, `serde_json`, and `thiserror`; performs zero network I/O and pulls in neither `reqwest`, `ureq`, nor `tokio`.

## Verification

```sh
cargo relega test http
cargo test --locked -p relega-telegram-http
```

## Related crates & docs

- [Client & Transports Guide](https://github.com/bondiano/relega/blob/main/docs/client.md) · [HTTP Transports ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/http-transports.md)
- Sibling crates: [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) · [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md) · [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
