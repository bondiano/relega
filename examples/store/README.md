# Relega Store Bot

[Project](../../README.md) · [Examples](../README.md) · [Telegram Guide](https://bondiano.github.io/relega/docs/telegram-guide/) · [Storage](https://bondiano.github.io/relega/docs/storage/) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/)

Offline-verified Telegram Store bot demonstrating deep links, paginated inline search, Telegram Stars and fiat invoices, shipping and pre-checkout validation under priority queuing, SQLite durable idempotent fulfillment with `Unknown` outbox tracking, Stars refunds/subscriptions, and paid media.

## Architecture and Modules

- **Store library (`src/lib.rs`):**
  - **Catalog, commands & deep links (`StoreState`, `StoreCommand`, `product_deep_link`):** `#[derive(BotCommands)]` handles `/start [sku]` as a read-only product preview. Deep-link helpers construct `start`, `startgroup`, and `startapp` URLs using explicit usernames or cached `getMe` (`GetMeCache`), with strict Telegram alphabet/length validation and base64url payload encoding.
  - **Inline catalog & pagination (`answer_catalog_inline_query`):** Uses ordered `InlineResults` builders and `InlinePage` pagination (`21/10`, `20/10`, strict offset and page-size checks up to 50) plus `chosen_inline_result` tracking.
  - **Invoices & shipping (`build_stars_invoice`, `build_stars_invoice_link`, `build_fiat_invoice`, `handle_shipping_query`):** Distinguishes XTR `StarsInvoice` (single price, no `provider_token`) from multi-price `FiatInvoice`, `SendInvoice -> Message` from `CreateInvoiceLink -> String`, and validates `ShippingAnswer` and `PreCheckoutAnswer` combinations before transport.
  - **Priority pre-checkout (`StoreState::validate_pre_checkout`, `handle_pre_checkout`):** Checks pending order, buyer, currency, amount, and stock, then answers on the high-priority `interactive` queue rule (`INTERACTIVE_QUEUE_RULE`).
  - **Durable fulfillment & Stars operations (`DurableStore`, `get_star_balance`, `get_star_transactions`, `set_star_subscription_canceled`, `send_paid_pack`):** Uses `SqliteDurableHost` to commit fulfillment, charge deduplication, refund intent, and outbound notification/refund effects atomically in SQLite, plus `sendPaidMedia` bound to `purchased_paid_media` payloads.
  - **Unified router (`store_plugin`):** Declarative `Router` dispatching `StoreCommand`, `inline_query`, `chosen_inline_result`, `shipping_query`, `pre_checkout_query`, `successful_payment`, and `purchased_paid_media`.
- **Offline binary (`src/main.rs`):** Instantiates a demo catalog and prints a validated product deep link without contacting Telegram.
- **Integration suite (`tests/store_flows.rs`):** Verifies deep links, inline pagination, invoice/shipping pre-send validation, priority pre-checkout under bulk queue saturation, payment wait expiration, durable fulfillment across restarts, `Unknown` effect handling, idempotent refunds, and paid media.

## Guarantees and Failure Boundaries

- **Deep links never grant authority:** `/start <sku>` previews catalog metadata only and never creates or fulfills an order.
- **Pre-checkout never fulfills:** Approving `pre_checkout_query` only validates checkout preconditions inside Telegram's 10-second window (even while a bulk send backlog saturates the lower-priority queue tier); fulfillment occurs exclusively on a matching `successful_payment`.
- **Payment wait isolation:** Mismatched payload or amount leaves an active `wait_successful_payment` open, and expired waits never fire on late payments.
- **Exact-once fulfillment and ambiguous effects:** Re-delivering the same `telegram_payment_charge_id` under a different `update_id` (including across SQLite restarts) commits an idempotent no-op with `fulfillment_count == 1` and a single outbox notification. If Telegram drops the `sendMessage` response, the order stays `Paid` while only the outbox effect enters `EffectStatus::Unknown` pending operator reconciliation.
- **Idempotent Stars refunds:** Refund intent and its non-idempotent outbox effect commit to SQLite before calling `refundStarPayment`. Repeated calls after completion observe `RefundStatus::AlreadyRefunded` with zero extra RPCs; a lost response records `RefundStatus::Unknown` and blocks blind duplicate refunds.
- **Pre-send validation & secret redaction:** Invalid XTR/fiat invoices, empty shipping lists, contradictory ok/error answers, and oversized inline answers fail before hitting transport; `FiatInvoice`'s `Debug` output redacts `provider_token`.

## Run and Test

```sh
cargo test --locked -p relega-store
cargo run --locked -p relega-store
```
