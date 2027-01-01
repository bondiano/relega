---
title: "Migrating from grammY to Relega"
description: "Translate familiar grammY TypeScript patterns — Composer, Context flavors, session, conversations, transformers, runner, and throttler — into typed Rust with Relega."
sidebar:
  label: "Migrating from grammY"
---

This guide maps common [`grammY`](https://grammy.dev/) TypeScript patterns (`Bot`, `Composer`, filter queries, `Context` flavors, `session`, `@grammyjs/conversations`, `bot.api.config.use`, `@grammyjs/runner`, `@grammyjs/auto-retry`, `@grammyjs/transformer-throttler`) to their idiomatic Relega equivalents in Rust.

## Core Concept Mapping

| `grammY` (TypeScript) | Relega (Rust) | Notes |
| --- | --- | --- |
| `new Bot(process.env.BOT_TOKEN!)` | `relega::telegram::client_from_token(env::var("BOT_TOKEN")?)?` | Returns `Telegram` (`Client<ReqwestTransport>`). Combine with `ClientDefaults` for global `parse_mode`, `protect_content`, etc. |
| `bot.command("start", handler)` | `Router::new().on(command("start"), handler)` or `#[derive(BotCommands)]` | Declaration-order dispatch; `BotFullInfo` auto-filters `/start@other_bot` in groups and `.sync_commands()` enables `setMyCommands` |
| `bot.on("message:text", handler)` | `.on(text, handler)` or `.on(text() & private(), handler)` | Typed matchers cover all 29 Bot API update kinds and compose with `&`, `\|`, and `!` |
| `new Composer()` + `bot.use(composer)` | `Router::new().scope("billing", billing_router)` / `.mount(...)` | Static composition with zero heap dispatch overhead and automatic `RouteMatch` tracing |
| `Context` flavors (`MyContext`) | `Ctx` + `Res<T>` + `State<S>` + `Grant<T>` | Missing dependencies (`Provides<T>`) or missing `.authorize(...)` proofs fail at **compile time** |
| `session({ initial })` | Per-key actor `State<S>` + `VersionedSessionStore` | Each `SessionKey` runs sequentially inside its own actor; zero race conditions without manual `sequentialize` |
| `@grammyjs/conversations` | `WaitHandle` / `#[derive(Scene)]` / `relega-flow` (`FlowEngine`) | Choose lightweight in-memory waits/scenes or crash-safe versioned `FlowEngine` backed by SQLite/Postgres/Redis |
| `InlineKeyboard` / `@grammyjs/menu` | `InlineKeyboard` + `#[derive(CallbackData)]` / `dialog!` | Compile-time 64-byte UTF-8 callback check; single-message live `dialog!` UIs with `@<rev>` fencing |
| `bot.api.config.use(transformer)` | `api.with_transformer(transformer_fn(...))` or `impl Transformer` | Runs `A -> B -> transport -> B -> A` over `RawRequest` (see [Bot API Transformers](/relega/docs/transformers/)) |
| `@grammyjs/transformer-throttler` | `RequestQueue::new(QueueConfig::telegram())` | The default profile limits requests to 30/s overall, 1/s per private chat and 20/min per group. Configure priority lanes with `QueueConfig::rules`. |
| `@grammyjs/auto-retry` | `api.with_retry(RetryPolicy::telega(), TokioSleeper)` | Respects `429 retry_after` and checks `method_info::is_idempotent` so non-idempotent POSTs never double-send blindly |
| `@grammyjs/runner` + `sequentialize` | `Registry::new(program, default_state)` + `Polling` | Built-in concurrent worker pool, bounded per-key FIFO mailboxes, backpressure, and graceful shutdown |
| `webhookCallback(bot, "express")` | `WebhookHandle::setup(...)` + `relega_axum::webhook_router` | Constant-time secret verification before reading body bytes, streaming `413` cap, `/healthz`, optional `WebhookIpFilter` |
| `bot.catch((err) => ...)` | `BotResult<S>` + `CatchPanicLayer` + `RestartBudget` | Failed turns leave committed session state untouched; panics are isolated per actor key |

## Handler & Middleware Comparison

### Before (`grammY`)

```ts
import { Bot, Context, session, InlineKeyboard } from "grammy";

interface SessionData {
  count: number;
}
type MyContext = Context & { session: SessionData };

const bot = new Bot<MyContext>(process.env.BOT_TOKEN!);
bot.use(session({ initial: (): SessionData => ({ count: 0 }) }));

bot.command("start", async (ctx) => {
  ctx.session.count += 1;
  const kb = new InlineKeyboard().text("Increment", "inc:1");
  await ctx.reply(`Visits: ${ctx.session.count}`, { reply_markup: kb });
});

bot.callbackQuery(/^inc:(\d+)$/, async (ctx) => {
  const delta = Number(ctx.match[1]);
  ctx.session.count += delta;
  await ctx.answerCallbackQuery();
  await ctx.editMessageText(`Visits: ${ctx.session.count}`);
});

bot.start();
```

### After (Relega)

Enable `relega` with its defaults and the `tokio` feature. Add `tokio` with `macros` and `rt-multi-thread`, then set `BOT_TOKEN`.

```rust
use relega::telegram::prelude::*;

#[derive(Clone, Default)]
struct Session {
    count: u64,
}

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "inc")]
enum Action {
    Add(u64),
}

async fn on_start(_: Command, State(mut s): State<Session>, ctx: Ctx) -> BotResult<Session> {
    s.count += 1;
    let kb = InlineKeyboard::builder()
        .button(inline_callback_data("Increment", &Action::Add(1))?)
        .build()?;
    ctx.answer(format!("Visits: {}", s.count)).keyboard(kb).await?;
    Ok(Change::Set(s))
}

async fn on_action(
    cb: Callback<Action>,
    State(mut s): State<Session>,
    ctx: Ctx,
) -> BotResult<Session> {
    let Action::Add(delta) = cb.data;
    s.count += delta;
    ctx.edit_text(format!("Visits: {}", s.count)).await?;
    Ok(Change::Set(s))
}

#[tokio::main]
async fn main() -> Result<(), BotError> {
    let router = Router::new()
        .on(command("start"), on_start)
        .on(callback_data::<Action>(), on_action)
        .layer(auto_callback_answer());

    polling_from_env_with_session(router, Session::default)?.run().await
}
```

## Key Architectural Differences

1. **No separate `runner` or `sequentialize` plugin needed:** In `grammY`, default `bot.start()` processes updates sequentially and switching to `@grammyjs/runner` requires adding `sequentialize()` to avoid session races. Relega's `Registry` runs different session keys (`by_chat_and_sender` or `by_chat`) in parallel while guaranteeing strict FIFO single-turn execution per key out of the box.
2. **Explicit atomic state commits:** Instead of mutating `ctx.session` in place, handlers return `Ok(Change::Handled)`, `Ok(Change::Set(next_state))`, or `Ok(Change::Pass)`. If an API call or database query fails midway, the actor's committed session stays clean.
3. **Compile-time DI and permissions instead of runtime `Context` flavors:** Registering a plugin in `grammY` that forgets to attach a property to `ctx` fails only at runtime. In Relega, extracting `Res<Db>` requires `Deps: Provides<Db>`, and extracting `Grant<Admin>` requires `.authorize(...)` on an enclosing router — both checked by `rustc`.
4. **Crash-safe flows vs replay-based conversations:** `@grammyjs/conversations` replays handler code from the beginning on each update (requiring careful `conversation.external(...)` wrapping around side effects). Relega's [`relega-flow`](/relega/docs/flows/) stores explicit versioned step transitions in SQLite/PostgreSQL/Redis so handlers never replay previous side effects.
5. **Continue with the scaling guides:** If you are coming from grammY's Advanced section, see [Scaling Up I: Large Codebase](/relega/docs/structuring/), [High Load](/relega/docs/scaling/), [Reliability](/relega/docs/reliability/), [Flood Limits](/relega/docs/flood-limits/), [Bot API Transformers](/relega/docs/transformers/), [Telegram Business](/relega/docs/telegram-business/), [Proxy Support](/relega/docs/proxy/), and the [Deployment Checklist](/relega/docs/deployment-checklist/).
