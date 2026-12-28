# relega-types

[Project](../../README.md) · [Architecture](../../docs/architecture.md) · [Telegram Guide](../../docs/telegram-guide.md) · [Code generator](../../codegen/README.md)

Telegram Bot API 10.5 models for `no_std` with `alloc`. The [core](../core/README.md) only needs these models when its `telegram` feature is enabled.

## Boundaries and invariants

- Internal dependencies: `∅`.
- External runtime dependencies: only `serde` and `serde_json` (verified by `cargo relega graph`).
- `unsafe` is forbidden (`unsafe_code = "forbid"`).
- The totality lint (`cargo relega style`) forbids `panic!`, `todo!`, `unimplemented!`, `unreachable!`, `.unwrap(`, and `.expect(` in `crates/types/src/` outside `#[cfg(test)]`. [Serde fixtures](tests/model_serde.rs) exercise invalid payloads and migration diagnostics.

## Modules

| Module | Responsibility |
| --- | --- |
| [`model`](src/generated/types.rs) | All 426 generated Bot API 10.5 structs and enums (including migration-aware diagnostics for legacy 10.4 payloads) |
| [`method_info`](src/generated/method_info.rs) | List of 194 methods and fail-closed idempotency table for retry policies |
| [`update_info`](src/generated/update_info.rs) | `UpdateKind`, `Update::event()`, and borrowed `UpdateEvent` across 29 update kinds. Unknown fields are preserved in `Update.extra` |
| [`primitives`](src/primitives.rs) | Hand-written `ChatId`, `ParseMode`, `RenderedText`, and the constant-tag trait `TaggedVariant` |
| [`target`](src/target.rs) | Normalized reply and edit destinations (`ChatTarget`, `MessageBinding`, `EditTarget`, `CallbackTarget`, `WidgetTarget`, `ReplyTarget`) that never fabricate private chat targets for chatless updates |
| [`codec`](src/codec.rs) | Internal panic-free `serde` adapters for single tagged fields |

`Update::event()` distinguishes [empty, unknown and ambiguous events](tests/update_event.rs). These are Telegram wire shapes. Applications choose their own actor keys. `method_info::is_idempotent` returns `false` for unknown methods and guides [client retries](../client/README.md#retry). It keeps no record of calls.

## Schema coverage vs. bot feature access

Having a type or method in the pinned Bot API 10.5 schema verifies **offline wire shape and JSON serialization/deserialization** (for example HTML widgets, unique gifts, business account gifts, TON wallet fields, and rich quotes). It does **not** imply that a specific bot token has live Telegram permission or platform enablement for that feature — Telegram still enforces per-bot and per-account feature access at delivery time.

## Verification

```sh
cargo relega test types
```
