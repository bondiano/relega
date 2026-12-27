# relega-webapp

[Project](../../README.md) · [Roadmap E4](../../docs/roadmap/ecosystem.md#e4)

Telegram Mini Apps (`WebApp`) `initData` parsing, cryptographic verification, and `answerWebAppQuery` helpers (`E4`).

## Trust Boundary

- `InitData::parse(raw)` parses raw URL-encoded query strings into an **unverified** `InitData` with typed `WebAppUser`, `WebAppChat`, `auth_date`, `query_id`, and optional fields.
- Only `BotSecretVerifier::verify` / `verify_at` (official HMAC-SHA256 with `"WebAppData"` key derivation) or `ThirdPartyVerifier::verify` / `verify_at` (Ed25519 over `"{bot_id}:WebAppData\n..."` using Telegram's official production or test public keys) can construct a `VerifiedInitData`.
- Protected handlers and `answer_web_app_query` accept `&VerifiedInitData`, so passing an unverified `InitData` is a compile error (`tests/compile_fail.rs`).
- Bot tokens, raw `initData`, `hash`, and `signature` values are held in redacted fields and never emitted in `Debug`, `Display`, error messages, or `tracing` events.

## Verification

```sh
cargo test --locked -p relega-webapp
```
