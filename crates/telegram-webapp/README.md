# relega-telegram-webapp

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Crypto](https://img.shields.io/badge/verify-HMAC--SHA256%20%7C%20Ed25519-0f766e)](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/lib.rs)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Type-enforced cryptographic verification for Telegram Mini Apps (`WebApp` `initData`) and Telegram Login Widget callbacks, plus `answerWebAppQuery` helpers — with zero HTTP or async-runtime dependencies.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/telegram-webapp.png" alt="relega-telegram-webapp — cosmic electrical relay cradling a holographic smartphone fused with a glowing cryptographic padlock shield" width="220" />
  <br />
  <sub><em><code>relega-telegram-webapp</code> — type-enforced cryptographic verification for Telegram Mini Apps and Login Widget payloads.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-telegram-webapp">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#trust-boundary--guarantees">Trust boundary</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-telegram-webapp?

Mini App backends frequently decode `initData` JSON and trust the `user.id` before verifying the signature, forget to enforce `auth_date` replay windows, accept duplicate query keys, or accidentally print bot tokens and raw signatures into error logs.

`relega-telegram-webapp` encodes the trust boundary directly into Rust's type system:

- **Unverified payloads cannot reach protected handlers.** [`InitData::parse`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/lib.rs) produces an unverified `InitData`. `VerifiedInitData` has **no public constructor** — passing an unverified `InitData` to protected handlers or `answer_web_app_query` fails to compile.
- **Both first-party HMAC-SHA256 & third-party Ed25519.** Supports official bot-secret verification (`BotSecretVerifier`, `"WebAppData"` key derivation) and third-party public-key verification (`ThirdPartyVerifier`, Ed25519 over `"{bot_id}:WebAppData\n..."` using Telegram's official production or test keys), plus browser Telegram Login Widget callbacks (`LoginWidgetVerifier`).
- **Explicit freshness & deterministic clock testing.** [`VerifyPolicy`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/lib.rs) enforces maximum payload age (default 24 h) and future clock skew (default 0 s), exposing `verify_at` / `parse_and_verify_at` so tests never depend on wall-clock time.
- **Zero secret leakage in logs.** Bot tokens, raw `initData`, `hash`, and `signature` fields use `secrecy` redaction and never appear in `Debug`, `Display`, error messages, or `tracing` events.

Use `relega-telegram-webapp` standalone or via the [`relega`](https://github.com/bondiano/relega/blob/main/README.md) facade (`features = ["webapp"]`).

## It provides

- **Mini Apps `initData` verification** ([`src/lib.rs`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/lib.rs)) — `InitData::parse` (rejecting duplicate keys, invalid percent-encoding, malformed JSON), `BotSecretVerifier` (constant-time HMAC-SHA256 via `subtle`), `ThirdPartyVerifier` (`TELEGRAM_PROD_PUBLIC_KEY` / `TELEGRAM_TEST_PUBLIC_KEY` Ed25519 via `ed25519-dalek`), `VerifyPolicy`, `VerifiedInitData`, and `answer_web_app_query`
- **Telegram Login Widget verification** ([`src/login_widget.rs`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/login_widget.rs)) — `LoginWidgetData`, `LoginWidgetVerifier` (`SHA256(bot_token)` + constant-time HMAC-SHA256 + `VerifyPolicy` freshness), and `VerifiedLoginWidget`
- **Environment selection** — re-exported `TelegramEnvironment` (aliased as `WebAppEnvironment`) and `public_key_bytes(environment)`

## Quick start

```toml
[dependencies]
relega-telegram-webapp = { path = "../relega/crates/telegram-webapp" }
```

```rust
use relega_telegram_webapp::{BotSecretVerifier, VerifyPolicy};

let verifier = BotSecretVerifier::new(bot_token);
let verified = verifier.parse_and_verify_at(
    raw_init_data,
    now_unix_secs,
    VerifyPolicy::new(300), // accept payloads at most 5 minutes old
)?;

if let Some(user) = verified.user() {
    println!("Verified Mini App user {}", user.id);
}
```

## Architecture

Untrusted query strings cross an explicit cryptographic promotion gate before any downstream handler or Bot API `answerWebAppQuery` call can consume user or chat identity.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/22-webapp-trust-boundary.svg" alt="WebApp and Login Widget trust boundary from unverified InitData::parse through HMAC-SHA256/Ed25519/Login verifiers and VerifyPolicy to VerifiedInitData" width="520" />
  <br />
  <sub><em>Type-enforced Mini App and Login Widget cryptographic promotion boundary (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/22-webapp-trust-boundary.d2">D2 source</a>).</em></sub>
</p>

```text
Untrusted Mini App / Login Widget query string
├── InitData::parse (rejects dup keys, bad %XX, bad JSON) -> InitData (UNVERIFIED)
│   ├── BotSecretVerifier::verify(_at)   [HMAC-SHA256("WebAppData", bot_token)]
│   └── ThirdPartyVerifier::verify(_at)  [Ed25519 prod/test public key]
├── LoginWidgetVerifier::verify(_at)     [HMAC-SHA256(SHA256(bot_token))]
└── VerifyPolicy (max age, max future skew)
    └── VerifiedInitData / VerifiedLoginWidget (private ctor, secrecy-redacted)
        └── Protected handler / answer_web_app_query(&api, &verified, result)
```

## Trust boundary & guarantees

| Layer | Guarantee |
| --- | --- |
| **Parsing (`InitData::parse`)** | Decodes typed `WebAppUser`, `WebAppChat`, `auth_date`, `query_id`, and optional fields; rejects duplicate query keys, invalid percent-encoding, and malformed JSON |
| **Promotion (`VerifiedInitData`)** | Private constructor; only `BotSecretVerifier` or `ThirdPartyVerifier` can mint it; protected endpoints and `answer_web_app_query` require `&VerifiedInitData` |
| **Freshness (`VerifyPolicy`)** | Bounds payload age (default 24 h) and future clock skew (default 0 s); deterministic `*_at` methods accept explicit UNIX timestamps |
| **Secret redaction** | Tokens, raw `initData`, `hash`, and `signature` values are held in `secrecy::SecretString` and omitted from `Debug`, `Display`, errors, and `tracing` |

## Features & boundaries

- **Features:** none (`std`).
- **Dependencies (`cargo relega graph`, `Build::WebApp`):** depends on `relega-telegram-client` (`default-features = false, features = ["std"]`), `relega-telegram-types`, `ed25519-dalek`, `hmac`, `sha2`, `subtle`, `secrecy`, `serde`, `serde_json`, `thiserror`, and `tracing`. Pulls in **zero** HTTP clients, Axum, Tokio, or SQLite dependencies, and never leaks into default `relega` builds.

## Verification

```sh
cargo test --locked -p relega-telegram-webapp
```

## Related crates & docs

- [Telegram Guide](https://github.com/bondiano/relega/blob/main/docs/telegram-guide.md) · [Architecture](https://github.com/bondiano/relega/blob/main/docs/architecture.md)
- Sibling crates: [`relega-telegram-types`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md) · [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) · [`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
