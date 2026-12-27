# Example 10 — Relega Store (`E1` + `E2`)

[Project](../../README.md) · [Roadmap E1–E2](../../docs/roadmap/ecosystem.md#e1)

End-to-end offline Telegram Store demonstrating:

- **E1 Deep Links & Inline Catalog:** `start`, `startgroup`, and `startapp` deep links (explicit username and `getMe`/`GetMeCache`), base64url payloads, ordered `InlineResults` builders, `InlinePage` pagination (`21/10`, `20/10`, strict offset/page-size validation), and `chosen_inline_result`.
- **E2 Payments, Stars & Paid Media:** XTR `StarsInvoice` (single price, no `provider_token`), multi-price `FiatInvoice`, distinct `SendInvoice -> Message` vs `CreateInvoiceLink -> String`, `ShippingAnswer` pre-send validation, `C6`-prioritized `pre_checkout_query` answering inside the 10-second window during active `wait_successful_payment` waits even under bulk saturation, `S7` SQLite durable idempotent fulfillment (duplicate `charge_id` across two `update_id`s commits once; lost notification response transitions only the outbox effect to `EffectStatus::Unknown`), Stars balance/history/idempotent refunds/subscriptions, and `sendPaidMedia` + `purchased_paid_media`.

## Verification

```sh
cargo test --locked -p relega-store
cargo run --locked -p relega-store
```
