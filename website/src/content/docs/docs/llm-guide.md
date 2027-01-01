---
title: "Relega LLM Coding Guide"
description: "Reference for AI assistants and developers generating idiomatic Relega Rust code (MSRV 1.94, edition 2024, #![forbid(unsafe_code)])."
sidebar:
  label: "LLM Coding Guide"
---

Reference for AI assistants and developers generating idiomatic Relega Rust code (MSRV `1.94`, edition `2024`, `#![forbid(unsafe_code)]`).

## 1. Imports and Preludes

Choose the prelude matching your target facade (or import explicitly from sub-modules):

```rust
use relega::telegram::prelude::*; // Telegram bots (core + Telegram stack)
// use relega::discord::prelude::*; // Native Discord API v10 bots
// use relega::omni::prelude::*;    // Shared Omni-Channel bots (Telegram + Discord + Web)
// use relega::web::prelude::*;     // Axum WebSocket + TopicHub realtime actors
// use relega::core::prelude::*;    // Strictly channel-neutral `#![no_std]` core
// use relega::prelude::*;          // Clash-free umbrella prelude (core + shared layers + facade modules)
```

For the polling helpers below, enable `tokio` in addition to the default `relega` features.

## 2. Routing, Commands, Callbacks, and `Ctx`

- Routes match in **declaration order** (first match wins). Combine matchers and predicates with `&`, `|`, `!` (for example `text() & private()`, `(command("a") | command("b")) & !private()`).
- Derive `#[derive(BotCommands)]` (defaults to `::relega`, no `crate = relega` needed) and dispatch with `.on(bot_commands::<Cmd>(), ok_handler)` paired with `.layer(default_command_usage_layer())` (or `.on_result(bot_commands::<Cmd>(), ok_handler, err_handler)` for custom error handling).
- `Polling` and `WebhookHandle` automatically seed `BotFullInfo` into `TurnScope`, so `command("help")` and `bot_commands::<Cmd>()` automatically accept `/help@this_bot` and reject `/help@other_bot` in groups.
- Extract `ctx: Ctx` (`Ctx<A = Telegram>`) in handlers for lazy `IntoFuture` calls (`ctx.answer(...)`, `ctx.reply(...)`, `ctx.edit_text(...)`, `ctx.answer_toast(...)`, `ctx.answer_alert(...)`, `ctx.delete()`, `ctx.copy_here()`) accepting plain strings, `text![...]` (`StyledText`), or `RenderedText`, and return `BotResult<S>` (`Result<Change<S>, BotError>`) so `?` works without `.map_err(...)`.
- Derive `#[derive(CallbackData)]` with `#[callback(prefix = "...")]` for structs and enums, build keyboards with `InlineKeyboard::builder().callback_data(label, &value).adjust([2, 1]).pagination(pag, PageCb).build()?`, and match with `callback_data::<MyCb>()`.
- Filter member transitions with `chat_member_transition(ChatMemberTransitions::JOIN | ChatMemberTransitions::PROMOTED)`.
- Attach `.layer(auto_callback_answer())` (or `PollingApp::auto_answer_callbacks()`) so button spinners never hang without manual `CallbackAnswerTracker` wiring, and attach per-route chat actions with `handler.with_typing()` or `handler.with_chat_action(ChatAction::UploadPhoto)`.
- Start single-bot long polling concisely via `relega::telegram::polling_from_env(router)?.sync_commands().auto_answer_callbacks().run().await` (or `polling_from_env_with_session(router, Session::default)` via `relega::telegram::prelude::*`).

## 3. Formatting and Rich Messages

- Build nested formatted text with `relega::telegram::format::StyledText` or the `relega::telegram::text![]` macro (`bold`, `italic`, `underline`, `strikethrough`, `spoiler`, `code`, `pre`, `link`, `mention`, `text_mention`, `custom_emoji`, `date_time`, `blockquote`, `expandable_blockquote`).
- Parse incoming/external markup via `relega::telegram::format::html::parse` and `relega::telegram::format::markdown_v2::parse`.
- Reverse-render incoming Telegram messages with `MessageTextExt`: `msg.to_styled_text()`, `msg.to_html()`, `msg.to_markdown_v2()`.
- Build Bot API 10.x `InputRichMessage` blocks with `relega::telegram::rich::RichMessage` (headers, paragraphs, tables, lists/checklists, quotes with credit, math, details, buttons) and attach local/byte files with `relega::telegram::client::rich::RichMessageUploads`.

## 4. Native Draft Streaming (LLM Bots, Bot API 10.5)

- Always wire `DraftRegistry` into `Registry::with_draft_registry(drafts.clone())` so `stopped_message_generation` cancels active drafts in pre-actor ingress before entering `by_chat` mailboxes (preventing deadlock).
- Inside the handler, allocate `let active = drafts.start(DraftTarget::new(chat_id));` and stream with `relega::telegram::client::stream::stream_draft(&api, active.target(), chunks, &TokioStreamClock::new(), &active.signal(), &active.config())` (or `stream_rich_draft` for `InputRichMessage`).
- For non-private chats or servers without draft support, explicitly opt into `stream_draft_with_edit_fallback(...)`.

## 5. Client Configuration and Multi-Bot

- Configure global defaults via `ClientDefaults`: `api.with_defaults(ClientDefaults::new().parse_mode(ParseMode::Html).disable_notification(true))`.
- Use `TelegramEnvironment::Test` (`ReqwestTransport::builder(token).environment(TelegramEnvironment::Test).build()`) for Telegram's test DC (`/test/`).
- Share one HTTP connection pool across bots with `api.with_transport(api.transport().with_token(other_token)?)`.
- For Telegram Managed Bots, fetch and validate tokens with `relega::telegram::client::managed_bot::resolve_managed_bot_token(&api, bot_user_id)`.
- Run N bots inside one shared `Registry` via `multi_bot_registry`, `MultiBotPolling`, `MultiBotWebhook`, and `relega_axum::multi_bot_webhook_router`, extracting `bot: ActiveBot<Telegram>` in handlers.

## 6. Broadcasts, Storage, and Observability

- Use `broadcast_text` / `broadcast_copy` / `Broadcast::new(...).checkpoint(store, "id").run_checked().await` for crash-resumable campaigns (enable `relega-tokio` feature `storage` for `KvBroadcastCheckpointStore` and `KvScheduleBackend`).
- Enable `feature = "metrics"` for client RPC counters/histograms and `MetricsSink` (`actors.add_sink(MetricsSink::new())`), paired with `examples/grafana/relega.json`.
- For Axum webhooks without an external WAF, pass `WebhookRouterConfig::new().telegram_ips_direct()` (or `.telegram_ips_via_trusted_proxy(...)`) to `webhook_router_with_config`.

## 7. Localization and Web Verification

- Use `relega_i18n::t!(scope, "key", name = user)` for compile-time key and placeholder checking (by default, TOML, JSON and FTL files under `locales/`); enable `relega-i18n` feature `fluent` for `FluentCatalog` with full CLDR plurals.
- Verify Mini Apps `initData` with `relega_telegram_webapp::BotSecretVerifier` / `ThirdPartyVerifier` and Telegram Login Widget callbacks with `relega_telegram_webapp::login_widget::LoginWidgetVerifier`.

## 8. Testing Patterns

- Use `relega_testing::conversation()` with `.send_album(...)`, `.click("Label")`, `.expect_request(...)`, `.expect_call::<SendMessage>(|req| ...)`, and `.run_stateful(...)`.
- Use `relega_testing::mock::stateful_telegram()` to test `editMessageText` (`message is not modified` / `message to edit not found`) and `deleteMessage` error handling offline.
