---
title: "Telegram Ecosystem & Intake"
description: "This guide covers Telegram's higher-level ecosystem features — deep links, inline mode, Telegram Stars and fiat payments, localization, Mini Apps, Telegram Business…"
---

This guide covers Telegram's higher-level ecosystem features — deep links, inline mode, Telegram Stars and fiat payments, localization, Mini Apps, Telegram Business, broadcasts, multi-bot hosting, observability — and the acknowledgment boundaries for polling and webhooks.

For core bot building blocks, see the focused guides:
- [Bot API 10.5](/relega/docs/bot-api-10.5/) · [Router & Commands](/relega/docs/router/) · [Client & Transports](/relega/docs/client/) · [Replies, Formatting & Streaming](/relega/docs/replies/)
- [Short Waits & Scenes](/relega/docs/scenes/) · [Persistent Flows](/relega/docs/flows/) · [Live-Message Dialogs](/relega/docs/dialogs/) · [Dependency Injection & Permissions](/relega/docs/dependency-injection/)

## Deep links

[`relega_core::deep_link`](https://github.com/bondiano/relega/blob/main/crates/core/src/deep_link.rs) and [`relega::telegram::deep_link_api`](https://github.com/bondiano/relega/blob/main/src/telegram/deep_link_api.rs) construct validated `start`, `startgroup`, and `startapp` links backed by cached `getMe` ([`GetMeCache`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs)), enforcing Telegram's base64url alphabet and 64-byte payload limits while treating incoming `DeepLinkStart` payloads as untrusted input.

## Inline mode

[`relega_telegram_client::inline`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/inline.rs) provides typed `InlineQueryResult` builders, cursor pagination (`offset`), and `ChosenInlineResult` handling. Route incoming queries with `inline_query` and `chosen_inline_result`.

## Payments, Telegram Stars, and paid media

[`relega_telegram_client::payments`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/payments.rs) provides typed helpers for invoices, invoice links, shipping queries, pre-checkout queries, successful payments, refunds, and `sendPaidMedia`.

- **Pre-checkout priority:** Telegram requires `answerPreCheckoutQuery` within 10 seconds. Pair payments with [`RequestQueue`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) priority lanes so pre-checkout answers jump ahead of background broadcasts.
- **Idempotent fulfillment:** persist order fulfillment under a stable business key via `SqliteDurableHost` / `PostgresDurableHost` and `OperationLedger` so crashes after payment never double-deliver or drop orders.
- See [`examples/store`](https://github.com/bondiano/relega/blob/main/examples/store/README.md) for a complete runnable store bot with deep links, inline catalog pagination, Stars + fiat payments, priority pre-checkout, refunds, and paid media.

## Localization (`relega-i18n`)

Enable `relega` feature `i18n` (and `fluent` for `.ftl` CLDR pluralization):

- **Transport-agnostic catalogs:** load translations from memory, JSON, TOML, or directories with BCP-47 fallback chains and per-user `UserLocales` overrides.
- **Compile-time checked macros:** `t!(crate = relega, scope, "greeting.welcome", name = user)` and `t_plural!(crate = relega, scope, "items", count, owner = user)` verify key existence and placeholder arguments against your locale files at build time and emit `include_bytes!` rebuild hooks.
- **Fluent CLDR (`feature = "fluent"`):** `FluentCatalog` supports `.ftl` templates and full CLDR plural rules.
- **Localized command menus:** integrate `Catalog` as a `CommandLocalizer` for `setMyCommands` and refresh live dialogs in place via `relega_flow::dialog::refresh_all`.

See [`crates/i18n/README.md`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md).

## Mini Apps & Login Widget (`relega-telegram-webapp`)

Enable `relega` feature `webapp` (zero HTTP, Tokio, or SQLite dependencies):

- **Telegram Mini Apps (`InitData`):** parses raw `initData` into an unverified [`InitData`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/lib.rs) and requires cryptographic verification (`BotSecretVerifier` HMAC-SHA256 or `ThirdPartyVerifier` Ed25519) with freshness and clock-skew checks to mint a [`VerifiedInitData`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/lib.rs) proof before calling `answer_web_app_query`.
- **Telegram Login Widget:** [`login_widget::LoginWidgetVerifier`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/login_widget.rs) validates widget callback signatures into a `VerifiedLoginWidget` proof.

See [`crates/telegram-webapp/README.md`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/README.md).

## Telegram Business (`relega::telegram::business`)

[`BusinessConnections`](https://github.com/bondiano/relega/blob/main/crates/core/src/business.rs) and `BusinessConnectionsPlugin` passively cache `business_connection` updates and expose `BusinessBotRights` (`can_reply`, `can_read_messages`, `can_delete_sent_messages`, etc.), with lazy `getBusinessConnection` fallback via `relega::telegram::business::resolve`, `read_message`, and `delete_messages`.

## Checkpointed broadcasts, multi-bot & metrics

- **Checkpointed broadcasts:** `Broadcast::new(...).checkpoint(store, "id").checkpoint_every(n).run_checked().await` (plus `broadcast_text` / `broadcast_copy`) resumes across crashes with recipient-list fingerprint checks and exclusive locking (enable `relega` feature `storage` for `KvBroadcastCheckpointStore` and `KvScheduleBackend`). With `RequestQueue` installed, `.allow_paid_broadcast(true)` uses the 1000/s `paid_broadcast` lane unless a rule was selected explicitly.
- **Multi-bot & Managed Bots:** [`relega_telegram_client::managed_bot`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/managed_bot.rs) validates sibling tokens reusing HTTP pools (`with_token`); [`relega_tokio::multibot`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/multibot.rs) hosts N bots in one shared `(BotId, K)` registry (`multi_bot_registry`, `ActiveBot<A>`, `MultiBotPolling`, `MultiBotWebhook`); [`relega_axum::multi_bot_webhook_router`](https://github.com/bondiano/relega/blob/main/crates/axum/src/lib.rs) routes `POST {base}/{bot_id}` with per-bot constant-time secret validation and optional Telegram CIDR `WebhookIpFilter`.
- **Prometheus metrics & Grafana (`feature = "metrics"`):** exports low-cardinality client RPC, Bot API error code, flood-wait, actor, job, and webhook metrics (`MetricsSink` + `relega-telegram-client/metrics`), matched to [`examples/grafana/relega.json`](https://github.com/bondiano/relega/blob/main/examples/grafana/relega.json).
- **Reactions:** [`relega_core::reactions`](https://github.com/bondiano/relega/blob/main/crates/core/src/reactions.rs) and [`relega_telegram_client::reactions`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/reactions.rs) compute typed reaction diffs/deltas and match `reaction_emoji` / `reaction_custom_emoji`.

<a id="ack"></a>

## Polling, webhooks, and the acknowledgment boundary

![Webhook edge guards, /healthz readiness, and InMemory vs Logged AckBoundary](/relega/diagrams/d2/16-webhook-operations.svg)

Both long polling ([`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md)) and webhooks ([`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md)) expose an explicit acknowledgment boundary — what must succeed before Telegram considers an update received:

| Intake mode | When Telegram receives confirmation | What a crash can lose |
| --- | --- | --- |
| **In-memory polling** (`Polling::new`) | Next `getUpdates` advances `offset` across the contiguous prefix admitted into actor mailboxes in RAM | Unfinished turns queued in memory |
| **Durable polling** (`Polling::durable_ingress`) | Next `getUpdates` advances `offset` only after `Tx1` commits the update and `(bot_id, update_id)` receipt in SQLite or PostgreSQL (preserving gaps such as `[41, 43, 44]` across restarts) | Nothing committed in `Tx1`; ambiguous external replies surface as `Unknown` in the outbox |
| **Cluster polling** (`Polling::cluster_ingress`) | `offset` advances only after quorum commit in `relega-cluster-net` via [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) | Nothing committed to quorum |
| **In-memory webhook** (`AckBoundary::InMemory`) | HTTP `200 OK` after enqueuing into RAM (optionally carrying an inline Bot API reply via `WebhookResponder` when `allow_webhook_reply: true`) | Unfinished turns in memory |
| **Logged webhook** (`AckBoundary::Logged` / cluster webhook) | HTTP `200 OK` only after durable `Tx1` or quorum commit; inline webhook replies are disabled so HTTP `200` never conflates intake with completion | Nothing committed; failed disk/quorum writes return `503` so Telegram retries |

For TLS termination, secret verification, graceful shutdown, and deployment templates, see the [Operations Guide](/relega/docs/operations/).
