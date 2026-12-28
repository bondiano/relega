# Building Telegram Bots with Relega

[Project overview](../README.md) · [Architecture](architecture.md) · [Storage](storage.md) · [Testing](testing.md) · [Operations](operations.md) · [Examples](../examples/README.md)

This guide covers Relega's Telegram bot model: routing and command parsing, middleware and authorization, replies and keyboards, multi-step flows and live-message dialogs, ecosystem crates, and polling/webhook intake boundaries.

## 1. Updates, routing, and commands

Relega generates all Bot API 10.5 data models, 194 typed requests, the idempotency table, and parsing for all 29 `Update` variants from [`codegen/api.json`](../codegen/api.json) (see [`relega-types`](../crates/types/README.md) and [`relega-client`](../crates/client/README.md)).

### Declaration-order routing

[`Router`](../crates/core/src/router.rs) implements `Plugin` and evaluates routes, mounted sub-routers, and plugins strictly **in declaration order** — the first matching rule wins. Place specific matchers ahead of broad catch-all fallbacks.

- **Built-in matchers** operate uniformly over `&Update`: `text`, `photo`, `album`, `command`, `commands`, `commands_for`, `exact`, `prefix`, `suffix`, `substring`, `regex` (opt-in `regex` feature), `callback`, `callback_prefix`, `callback_codec`, `has_entity`, `has_caption_entity`, `has_media`, and specialized matchers for all 29 update kinds (including inline queries, payments, reactions, and widget events).
- **Custom message matchers** use `on_message(|msg| ...)` without explicit type annotations.
- **Combinators:** combine predicates with short-circuiting `and`, `or`, `not` (`PredicateExt`), and combine matchers via `MatcherExt::when` and `MatcherExt::or_else_match`.
- **Named scopes:** `router.scope("billing", child)` or `child.named("billing")` records `RouteMatch` (`group_path`, `leaf`, `handler`) in `TurnScope` and tracing spans.
- **Reply targeting:** [`ChatTarget`](../crates/types/src/lib.rs) separates the reply destination (including `message_thread_id` for forum topics) from the actor's [`SessionKey`](../crates/core/src/session.rs).

### Typed commands and menus

- **Multi-command enums:** derive `#[derive(BotCommands)]` and route with `bot_commands::<MyCommands>()` or `bot_commands_for::<MyCommands>("bot_username")` via `Router::on_result(matcher, ok_handler, err_handler)`.
- **Single-argument commands:** `command_args::<T>("limit")` and `command_args_for::<T>("limit", "bot_name")` parse `T: FromStr` and pair with [`usage_reply`](../src/command_args.rs) so missing, malformed, or trailing arguments reply with usage guidance without mutating session state. Commands directed at `@other_bot` pass through untouched.
- **Static `allowed_updates` inference:** every built-in matcher and plugin reports its handled update kinds via `Program::metadata()`. Polling and webhook setup derive `allowed_updates` automatically (preserving opt-in `chat_member`, `message_reaction`, and `message_reaction_count` updates even alongside opaque custom matchers). Override explicitly with `.allowed_updates(...)` or extend with `.extra_allowed_updates(...)`.
- **Command menu publication:** opt in with `Polling::sync_commands(CommandSyncConfig::new())` or `WebhookHandle::setup_with_commands(...)`. Supports per-scope menus (`AllPrivateChats`, `AllGroupChats`, etc.) and localized descriptions via `CommandLocalizer` (for example `relega_i18n::Catalog`). Menu publication runs at startup before `on_start`; any failure aborts startup immediately.

## 2. Services, middleware, per-update data, and permissions

Relega separates four lifetimes explicitly:

| Lifetime | Mechanism | Rules |
| --- | --- | --- |
| Application lifetime | `Provides<T>` + `Res<T>` extractor | Static dependency injection; adding a service to `Deps` does not change unrelated handlers |
| Actor session lifetime | `State<S>` extractor | Lives per `SessionKey` across turns; replaced only on `Change::Set` |
| Single-turn facts | [`TurnScope`](../crates/core/src/scope.rs) | Stores typed per-update data (such as active locale, route metadata, callback-answer state) and drops automatically at turn end |
| Single-turn capability proof | [`Grant<T>`](../crates/core/src/router.rs) | Produced by `.authorize(check, on_deny)` and consumed by handlers via `Deref` or `.get()`. `!Sync` and `!Clone` with a private inner value so storing a grant inside a `Sync` session fails to compile |

- **Middleware order:** `Router::layer` wraps matched routes; panic recovery, per-key rate limiting (`RateLimitLayer`), and audit/typing layers compose statically.
- **Authorization denial is terminal:** when `.authorize(check, on_deny)` rejects a request, `on_deny` runs and the router stops — control does not fall through to lower-priority fallback routes.
- **Role checks:** [`RoleChecker`](../crates/tokio/src/roles.rs) and `RoleGuardLayer` enforce Telegram chat-member roles (`Creator`, `Administrator`, `Member`, etc.) via `getChatMember` with configurable TTL caching (`ttl = 0` forces fresh lookups per check).
- **Early pre-actor filters:** [`Registry::early_filter`](../crates/tokio/src/registry.rs) runs before spawning an actor, loading a session, extracting keys, or durable polling admission. Returning `EarlyAction::Stop` drops unwanted updates at the edge.

## 3. Replies, formatting, streaming, keyboards, and albums

- **Replies and formatting:** [`relega_client::reply`](../crates/client/src/reply.rs) and [`relega::reply`](../src/reply.rs) provide lazy reply builders (`reply_text`, `reply_photo`, `reply_album`, ephemeral callback replies) with [`relega_core::format`](../crates/core/src/format.rs) HTML / MarkdownV2 escaping, default parse modes, and lossless UTF-16 message splitting that respects Telegram's 4096-character limit and entity boundaries.
- **Streaming text:** [`relega_client::stream`](../crates/client/src/stream.rs) throttles live message edits, rolls over cleanly into follow-up messages on length limits, cancels flush timers cleanly on completion, and surfaces ambiguous send errors as `Unknown` outcomes.
- **Keyboards and typed callbacks:** [`relega_core::keyboard`](../crates/core/src/keyboard.rs) builds reply and inline keyboards with typed [`CallbackCodec`](../crates/core/src/keyboard.rs) encoders/decoders (supporting UTF-8/Cyrillic payloads and custom delimiters). Callback helpers track answer state in `TurnScope` so each callback query is answered at most once and rolls back cleanly if the answer call fails.
- **Albums and chat actions:** outbound albums validate item counts (2–10) and media compatibility before reading file bytes ([`relega_client::album`](../crates/client/src/album.rs)); inbound media groups assemble fragments per chat and media group ID with sliding-window debouncing, cross-chat isolation, shutdown flush, and active-wait bypass ([`relega_core::album`](../crates/core/src/album.rs)); [`ChatActionGuard`](../crates/tokio/src/chat_action.rs) sends an immediate chat action and repeats every 4 seconds (preserving forum topic threads) until dropped or timed out.

## 4. Choosing a multi-step conversation mechanism

Relega offers three progressively stronger tools for multi-step interactions. Pick the simplest one whose recovery boundary fits the task:

| Mechanism | Crate / Feature | Persistence & recovery | Best fit |
| --- | --- | --- | --- |
| **Scene + short wait** (`#[derive(Scene)]`, `impl_scene!`, `WaitHandle`) | `relega-core` (default) | Session state persists if stored via `VersionedSessionStore`; in-flight `Wait` continuations are in-memory only | Linear forms, confirmations, admin flows, cross-channel scenes (see [`examples/admin_feature`](../examples/admin_feature/admin.rs) and [`examples/shared/profile.rs`](../examples/shared/profile.rs)) |
| **Persistent flow** (`#[derive(FlowStep)]`, `FlowEngine`, `FlowRegistry`, `DurableFlowDriver`) | `relega-flow` (default, zero Telegram/Tokio deps) | Versioned `FlowInstance` (`envelope_version` + `data_version`), refactor-safe `#[step("wire")]` keys, dual deadlines (total TTL + per-wait timeout), subflows, fork/join, and crash-safe confirm-vs-timeout races | Multi-step business processes that must survive restarts across SQLite, PostgreSQL, or Redis/Valkey |
| **Live-message dialog** (`dialog!` DSL, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`, `DialogEngine`, 9 widgets, nested subdialogs) | `relega-flow` (`dialog` feature) | Persists dialog state + step history; edits a single live message (`EditLive`, `ResendOnUserMessage`, `AlwaysResend`, text ↔ media transitions); fences every callback with a base36 render revision `@<rev>` | Rich interactive Telegram UIs with menus, pagers, calendars, multi-selects, and embedded subdialogs (see [`examples/restaurant`](../examples/restaurant/README.md)) |

See [`crates/flow/README.md`](../crates/flow/README.md) for widget details, `DialogEnv`, and graph export (`to_dot` / `to_mermaid`).

## 5. Telegram ecosystem features

- **Deep links:** [`relega_core::deep_link`](../crates/core/src/deep_link.rs) and [`relega::deep_link_api`](../src/deep_link_api.rs) build validated `start`, `startgroup`, and `startapp` links backed by cached `getMe` (`GetMeCache`), enforcing Telegram's base64url alphabet and 64-byte payload limits while treating deep-link payloads as untrusted input.
- **Inline mode:** [`relega_client::inline`](../crates/client/src/inline.rs) builds typed `InlineQueryResult` lists, cursor pagination, and `ChosenInlineResult` handling.
- **Payments, Telegram Stars, and paid media:** [`relega_client::payments`](../crates/client/src/payments.rs) provides typed invoice, link, shipping, pre-checkout, successful-payment, refund, and paid-media helpers. Pair with [`RequestQueue`](../crates/tokio/README.md) priority lanes so `answerPreCheckoutQuery` stays inside Telegram's 10-second deadline even under bulk broadcast saturation, and persist fulfillment idempotently via `SqliteDurableHost` / `PostgresDurableHost` (see [`examples/store`](../examples/store/README.md)).
- **Localization (`relega-i18n`):** transport-agnostic catalogs loaded from memory, JSON, TOML, or directories with BCP-47 fallback chains, East Slavic and English plural rules, `TurnScope` locale binding, and optional `SetMyCommands` localization (`telegram` feature). See [`crates/i18n/README.md`](../crates/i18n/README.md).
- **Mini Apps (`relega-webapp`):** parses raw `initData` into an unverified [`InitData`](../crates/webapp/src/lib.rs) and requires cryptographic verification (`BotSecretVerifier` HMAC-SHA256 or `ThirdPartyVerifier` Ed25519) with freshness/skew checks to produce a [`VerifiedInitData`](../crates/webapp/src/lib.rs) proof before calling `answer_web_app_query`. Passing unverified `InitData` where `VerifiedInitData` is required fails to compile. See [`crates/webapp/README.md`](../crates/webapp/README.md).
- **Reactions and Bot API 10.5 events:** [`relega_core::reactions`](../crates/core/src/reactions.rs) and [`relega_client::reactions`](../crates/client/src/reactions.rs) compute typed reaction diffs/deltas and route specialized Bot API 10.4/10.5 updates (widgets, themes, gifts, rich quotes).

<a id="ack"></a>

## 6. Polling, webhooks, and the acknowledgment boundary

Both long polling ([`relega-tokio`](../crates/tokio/README.md)) and webhooks ([`relega-axum`](../crates/axum/README.md)) expose an explicit acknowledgment boundary — what must succeed before Telegram considers an update received:

| Intake mode | When Telegram receives confirmation | What a crash can lose |
| --- | --- | --- |
| **In-memory polling** (`Polling::new`) | Next `getUpdates` advances `offset` across the contiguous prefix admitted into actor mailboxes in RAM | Unfinished turns queued in memory |
| **Durable polling** (`Polling::durable_ingress`) | Next `getUpdates` advances `offset` only after `Tx1` commits the update and `(bot_id, update_id)` receipt in SQLite or PostgreSQL (preserving gaps such as `[41, 43, 44]` across restarts) | Nothing committed in `Tx1`; ambiguous external replies surface as `Unknown` in the outbox |
| **Cluster polling** (`Polling::cluster_ingress`) | `offset` advances only after quorum commit in `relega-cluster-net` via [`relega-cluster-telegram`](../crates/cluster-telegram/README.md) | Nothing committed to quorum |
| **In-memory webhook** (`AckBoundary::InMemory`) | HTTP `200 OK` after enqueuing into RAM (optionally carrying an inline Bot API reply via `WebhookResponder` when `allow_webhook_reply: true`) | Unfinished turns in memory |
| **Logged webhook** (`AckBoundary::Logged` / cluster webhook) | HTTP `200 OK` only after durable `Tx1` or quorum commit; inline webhook replies are disabled so HTTP `200` never conflates intake with completion | Nothing committed; failed disk/quorum writes return `503` so Telegram retries |

For TLS termination, secret verification, graceful shutdown, and deployment templates, see the [Operations Guide](operations.md).
