---
title: "Migrating from Python `aiogram` v3 to Relega"
description: "This guide translates familiar aiogram 3.x concepts (Router, CallbackData, FSMContext, BaseMiddleware, DefaultBotProperties) into Relega's typed Rust equivalents."
sidebar:
  label: "Migrating from aiogram v3"
---

This guide translates familiar `aiogram` 3.x concepts (`Router`, `CallbackData`, `FSMContext`, `BaseMiddleware`, `DefaultBotProperties`) into Relega's typed Rust equivalents.

## Concept Mapping

| `aiogram` v3 | Relega | Notes |
| --- | --- | --- |
| `Bot(token, default=DefaultBotProperties(...))` | `relega::telegram::client_from_token(token)?.with_defaults(ClientDefaults::new()...)` | Injects `parse_mode`, `link_preview_options`, `protect_content`, `disable_notification`, `allow_paid_broadcast` |
| `Router()` + `@router.message(Command("start"))` | `Router::new().on(command("start"), handler)` | Declaration order wins; `BotFullInfo` is auto-seeded so `/start@other_bot` is filtered automatically |
| `class MyCb(CallbackData, prefix="item"): id: int` | `#[derive(CallbackData)] #[callback(prefix = "item")] struct MyCb { id: u64 }` | Validates separator isolation and Telegram's 64-byte UTF-8 limit; match with `callback_data::<MyCb>()` |
| `F.chat_member` + `IS_MEMBER >> IS_ADMIN` | `chat_member_transition(ChatMemberTransitions::PROMOTED)` | Bitmask combinator (`JOIN \| LEAVE \| PROMOTED \| DEMOTED \| RESTRICTED \| BANNED \| UNBANNED`) |
| `StatesGroup` + `FSMContext` | `#[derive(Scene)]` + `impl_scene!` or `#[derive(DialogForm)]` / `dialog!` | Type-checked stages; optional crash-safe persistence via `relega-flow` + SQLite/Postgres/Redis |
| `BaseMiddleware` | `Middleware` trait + `Router::layer(...)` | Static dispatch; built-in `CallbackAnswerLayer`, `RateLimitLayer`, `ChatActionLayer`, `CatchPanicLayer`, `TimeoutLayer` |
| `CallbackAnswerMiddleware` | `auto_callback_answer()` (or `PollingApp::auto_answer_callbacks()`) | Hybrid tracking observes direct `AnswerCallbackQuery` calls (auto-tracked on `Telegram`) and `ctx.answer_toast` / `TurnScope` helpers |
| `Dispatcher` + `dp.start_polling(bot1, bot2)` | `multi_bot_registry(...)` + `MultiBotPolling` / `MultiBotWebhook` | Shared limits, `(BotId, K)` session isolation, dynamic `add_bot`/`remove_bot`, `ActiveBot<Telegram>` extractor |
| `aiogram.utils.formatting` (`Bold(Italic(...))`) | `relega::telegram::text![bold(italic("..."))]` / `StyledText` | Plus `html::parse`, `markdown_v2::parse`, and `msg.to_html()` / `msg.to_markdown_v2()` |
| `aiogram.webhook.aiohttp_server` | `relega_axum::webhook_router_with_config(...)` | Constant-time secret check before body read + optional `WebhookIpFilter` for Telegram CIDRs |
| `aiogram.utils.i18n` / Fluent | `relega-i18n` (`t!` macro + optional `fluent` feature) | Compile-time key/placeholder checks and optional `.ftl` CLDR pluralization |

## CallbackData Side-by-Side

### Before (`aiogram` v3)

```python
class OrderCb(CallbackData, prefix="ord"):
    action: str
    order_id: int

@router.callback_query(OrderCb.filter(F.action == "cancel"))
async def cancel_order(query: CallbackQuery, callback_data: OrderCb):
    await query.message.edit_text(f"Cancelled #{callback_data.order_id}")
    await query.answer()
```

### After (Relega)

```rust
use relega::telegram::prelude::*;

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "ord")]
enum OrderCb {
    Cancel(u64),
}

let router = Router::<(), BotError, Telegram>::new()
    .on(callback_data::<OrderCb>(), |cb: Callback<OrderCb>, ctx: Ctx| async move {
        let OrderCb::Cancel(order_id) = cb.data;
        ctx.edit_text(format!("Cancelled #{order_id}")).await?;
        Ok(Change::Handled)
    })
    .layer(auto_callback_answer());
```

## Concurrency Model

In `aiogram`, handlers for the same chat can interleave concurrently unless you add per-chat locks. In Relega, each `SessionKey` (`by_chat_and_sender` by default, or `by_chat`) is owned by a single actor processing one turn at a time, eliminating race conditions on session state while different chats run in parallel. For long-running LLM draft streams where the user can click Stop mid-turn, `Registry::with_draft_registry(drafts)` intercepts `stopped_message_generation` before the actor mailbox so cancellation is immediate.
