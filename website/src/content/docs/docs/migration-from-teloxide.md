---
title: "Migrating from `teloxide` to Relega"
description: "This guide maps common teloxide patterns to their Relega equivalents and highlights key architectural differences."
sidebar:
  label: "Migrating from teloxide"
---

This guide maps common `teloxide` patterns to their Relega equivalents and highlights key architectural differences.

## Core Concept Mapping

| `teloxide` | Relega | Notes |
| --- | --- | --- |
| `Bot::from_env()` | `relega::telegram::client_from_token(env::var("BOT_TOKEN")?)?` | Returns `Telegram` (`Client<ReqwestTransport>`). Use `ClientDefaults` for global `parse_mode`, `protect_content`, etc. |
| `dptree::entry().branch(...)` | `Router::new().on(...).on(...)` | Static type-checked dispatch in declaration order; zero runtime `TypeMap` panics for `Res<T>` and `State<S>` |
| `#[derive(BotCommands)]` | `#[derive(BotCommands)]` | Pairs with `.on(bot_commands::<Cmd>(), ok)` + `default_command_usage_layer()`, `.on_result(...)`, and automatic `setMyCommands` sync |
| `dptree::deps![...]` | `Bot::new(deps)` + `Provides<T>` + `Res<T>` / `Ctx` | Missing dependencies fail at **compile time**, not at runtime (`Provides<T> for T` is built in) |
| `Dialogue<S, Storage>` | `State<S>` + `#[derive(Scene)]` / `relega-flow` / `dialog!` | Choose in-memory `Scene`, crash-safe `FlowEngine`, or single-message `dialog!` |
| `Dispatcher::builder(...).build().dispatch()` | `polling_from_env(router)?.run().await` (or `Registry` + `Polling`) | Bounded per-key actor mailboxes, supervision, graceful shutdown, and backpressure |
| `webhooks::axum` | `WebhookHandle::setup(...)` + `relega_axum::webhook_router` | Constant-time secret check before reading body bytes, streaming 413 cap, optional `WebhookIpFilter` |
| `teloxide::utils::html` | `relega::telegram::format::{StyledText, text!, html, markdown_v2}` | Nested formatting tree (pass directly to `ctx.answer(text![...])`) + HTML/MarkdownV2 parsers + `MessageTextExt` |
| `Request::send().await` | `ctx.answer(...).await?` or `api.execute(SendMessage::new(...)).await` | Lazy `IntoFuture` helpers on `Ctx`, plus 194 plain `Request` structs for direct transport control |
| `bot.throttle(...)` | `RequestQueue` (`Client::with_transformer`) | Priority lanes, per-chat pacing, and automatic 1000/s `paid_broadcast` lane |

## Handler Signature Comparison

### Before (`teloxide`)

```rust
async fn answer(bot: Bot, msg: Message, cmd: Command) -> ResponseResult<()> {
    match cmd {
        Command::Help => {
            bot.send_message(msg.chat.id, Command::descriptions().to_string()).await?;
        }
    }
    Ok(())
}
```

### After (Relega)

```rust
use relega::telegram::prelude::*;

#[derive(BotCommands)]
enum Cmd {
    /// Show help
    Help,
}

async fn answer(cmd: Cmd, ctx: Ctx) -> BotResult {
    match cmd {
        Cmd::Help => {
            ctx.answer("Available commands...").await?;
        }
    }
    Ok(Change::Handled)
}
```

## Key Differences to Expect

1. **Explicit state transitions:** Handlers return `Ok(Change::Handled)`, `Ok(Change::Set(next_state))`, or `Ok(Change::Pass)` instead of mutating dialogue storage mid-handler. Failed turns leave the committed state untouched.
2. **Compile-time DI and authorization:** `Res<T>` requires `Deps: Provides<T>`, and `Grant<Admin>` requires `.authorize(...)` on the enclosing router — forgetting either is a compile error.
3. **Offline deterministic tests:** Replace ad-hoc mocks with `relega_testing::conversation()` and `stateful_telegram()` to test entire command/callback/dialog flows without network I/O.
4. **Bot API 10.5 native features:** Out-of-the-box support for `sendMessageDraft` / `sendRichMessageDraft` + `DraftRegistry` (`stopped_message_generation`), `RichMessage` builder, `#[derive(CallbackData)]`, and multi-bot hosting inside one `Registry`.
