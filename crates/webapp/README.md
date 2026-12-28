# `relega-webapp`

[Project](../../README.md) · [Telegram Guide](../../docs/telegram-guide.md) · [Architecture](../../docs/architecture.md)

Telegram Mini Apps (`WebApp`) `initData` and Telegram Login Widget parsing, cryptographic verification, and `answerWebAppQuery` helpers.

## Trust boundary & guarantees

- **Typed unverified parsing:** [`InitData::parse`](src/lib.rs) decodes raw URL-encoded query strings into an **unverified** `InitData` with typed `WebAppUser`, `WebAppChat`, `auth_date`, `query_id`, and optional fields, rejecting duplicate keys, invalid percent-encoding, and malformed JSON.
- **Cryptographic promotion:** `VerifiedInitData` has no public constructor. Only [`BotSecretVerifier::verify`](src/lib.rs) / `verify_at` (official HMAC-SHA256 with `"WebAppData"` key derivation) or [`ThirdPartyVerifier::verify`](src/lib.rs) / `verify_at` (strict Ed25519 over `"{bot_id}:WebAppData\n..."` using Telegram's official production or test public keys) can construct a `VerifiedInitData`.
- **Freshness enforcement:** [`VerifyPolicy`](src/lib.rs) enforces maximum payload age (default 24 h) and maximum future clock skew (default 0 s), with explicit-timestamp `verify_at` / `parse_and_verify_at` entry points for deterministic tests.
- **Compile-time enforcement:** protected handlers and [`answer_web_app_query`](src/lib.rs) require `&VerifiedInitData`, so passing an unverified `InitData` fails to compile.
- **Telegram Login Widget (`login_widget`):** [`LoginWidgetData`](src/login_widget.rs) + [`LoginWidgetVerifier`](src/login_widget.rs) verify browser login callbacks using `SHA256(bot_token)` + HMAC-SHA256 and [`VerifyPolicy`](src/lib.rs) freshness checks, producing [`VerifiedLoginWidget`](src/login_widget.rs).
- **Secret redaction:** bot tokens, raw `initData`, `hash`, and `signature` values are held in redacted fields (`secrecy`) and never emitted in `Debug`, `Display`, error messages, or `tracing` events.

## Usage

```rust
use relega_webapp::{BotSecretVerifier, VerifyPolicy};

let verifier = BotSecretVerifier::new(bot_token);
let verified = verifier.parse_and_verify_at(raw_init_data, now_unix_secs, VerifyPolicy::new(300))?;
if let Some(user) = verified.user() {
    println!("Verified Mini App user {}", user.id);
}
```

## Boundaries

- Depends on `relega-client` and `relega-types` (plus crypto, `secrecy`, and `tracing`); pulls in no async runtime or HTTP client.

## Verification

```sh
cargo test --locked -p relega-webapp
```
