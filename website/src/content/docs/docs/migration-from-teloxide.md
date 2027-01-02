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

## Runnable Migration Benchmark (`teloxide` → Relega)

A complete CI-compiled migration pair lives in [`tests/migration_teloxide.rs`](https://github.com/bondiano/relega/blob/main/tests/migration_teloxide.rs) and runs on every CI push (`cargo test -p relega --test migration_teloxide`).

### Step-by-Step Port of One Stateful Command + Form Edit

1. **Replace `#[derive(BotCommands)]` + manual `dptree::filter_command`:** keep the enum shape, drop `#[command(rename_rule = ...)]` glue where defaults match, and register via `Router::new().on_typed_commands(handle_cmd)` so command specs export into `setMyCommands` automatically from `handle_cmd`'s argument type.
2. **Replace string-encoded callback buttons:** replace `format!("shop:inc:{id}:{rev}")` + manual `split(':')` parsing with `#[derive(CallbackData)]` + `InlineKeyboard::builder().callback_data(...)` + `.on(callback_data::<OrderAction>(), handle_action)`.
3. **Replace mid-handler `dialogue.update(...)` mutations:** extract `State(mut form): State<OrderForm>` and return `Ok(Change::Set(form))` only after all replies succeed.
4. **Replace ad-hoc HTTP mocks:** run the command and callback edits offline through `relega_testing::conversation()` and `stateful_telegram()`.
5. **Verify stale-button protection:** assert that replaying an older revision's button leaves `form.quantity` unchanged.

### Measured Porting Report (Internal Trial, `0.4.0` Baseline)

| Metric | `teloxide` baseline | Relega (`tests/migration_teloxide.rs`) |
| --- | --- | --- |
| Manual routing / callback parsing glue | ~45 LOC (`dptree::entry` + `split(':')` + `Dialogue::update`) | **~14 LOC** (`on_typed_commands` + `#[derive(CallbackData)]`) |
| Command menu sync (`setMyCommands`) | Manual `Command::bot_commands()` call | Automatic from `Bot::metadata().commands` |
| Compile-time errors caught during port | 0 (missing deps / bad callback string panic or fail at runtime) | 2 caught at compile time: missing `Provides<T>` on service container; returning `()` instead of `Result<Change<S>, E>` |
| Time to first passing form edit (offline test) | N/A (requires live token or custom mock server) | **~8 min** port + **< 2 s** incremental `cargo test` edit cycle |

> Note: this timing reflects a clean workspace-internal migration trial; external team onboarding measurements are tracked separately in the `0.5.0` pilot report.
