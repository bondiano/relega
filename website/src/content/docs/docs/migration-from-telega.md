---
title: "Migrating from Telega (Gleam) to Relega (Rust)"
description: "Port Telega routes, guard checks and command arguments to Relega with explicit rule ordering."
sidebar:
  label: "Migrating from Telega (Gleam)"
---

This guide documents the deliberate behavioral differences between Telega (`telega-gleam` 4.0.1) and Relega's static plugin router, along with direct equivalents for Telega router combinators, ecosystem modules, and runtime APIs.

## 1. Rule order: declaration order vs. Telega reverse order

In **Relega**, every route, mounted group, and plugin runs strictly **in declaration order**, and the **first matching rule wins**.

In **Telega**, `router.on_*` prepends to an internal list so later calls take precedence over earlier ones (and text/callback routes have separate precedence).

### Broad text before exact match

Because Relega evaluates top-to-bottom, placing a broad `text` rule ahead of `exact("ping")` **shadows** `exact("ping")`:

```rust
use relega::telegram::prelude::*;

async fn fallback_handler(_: Text, ctx: Ctx) -> BotResult {
    ctx.answer("Try ping").await?;
    Ok(Change::Handled)
}

async fn ping_handler(_: Text, ctx: Ctx) -> BotResult {
    ctx.answer("pong").await?;
    Ok(Change::Handled)
}

// Broad rule wins for "ping" too because it is declared first:
let shadowed = Router::<(), BotError, Telegram>::new()
    .on(text, fallback_handler)
    .on(exact("ping"), ping_handler);
```

When migrating from Telega, move broad catch-all handlers to the **bottom** as an explicit fallback:

```rust
use relega::telegram::prelude::*;

async fn fallback_handler(_: Text, ctx: Ctx) -> BotResult {
    ctx.answer("Try ping").await?;
    Ok(Change::Handled)
}

async fn ping_handler(_: Text, ctx: Ctx) -> BotResult {
    ctx.answer("pong").await?;
    Ok(Change::Handled)
}

// Exact rule runs first; unrelated text falls through to the explicit fallback:
let explicit_fallback = Router::<(), BotError, Telegram>::new()
    .on(exact("ping"), ping_handler)
    .on(text, fallback_handler);
```

Both orders are verified in [`tests/routing_and_middleware.rs`](https://github.com/bondiano/relega/blob/main/tests/routing_and_middleware.rs).

## 2. Router combinator equivalents

| Telega combinator | Relega equivalent | Notes |
| --- | --- | --- |
| `compose` / `merge` | `(plugin_a, plugin_b)` or `Bot::new(deps).plugin(a).plugin(b)` | Heterogeneous static tuples; zero `Box<dyn Plugin>` |
| `append` | `router.on(matcher, handler)` / `router.mount(child)` | Evaluated in exact declaration order |
| `branch` | Nested `Router::new().on(...).run_if(guard)` mounted with `.mount(...)` | If guard passes and no child matches, next group sees the original session |
| `scope` | `router.scope("billing", child)` or `child.named("billing")` | Records `RouteMatch` (`group_path`, `leaf`, `handler`) in `TurnScope` + `tracing` |
| Jump to named rejection branch | `.authorize(check, on_deny)` | Denial handler is terminal — does not fall through to fallback routes |

## 3. Matchers, combinators, and typed command arguments

- Built-in matchers (`text`, `photo`, `album`, `command`, `commands`, `commands_for`, `exact`, `prefix`, `suffix`, `substring`, `regex` behind optional `regex` feature, `callback`, `callback_prefix`, `callback_codec`, `has_entity`, `has_caption_entity`, `has_media`, plus all 29 Bot API update kinds) work uniformly over `&Update`.
- Custom `&Message` closures use `on_message(|msg| ...)` without writing a type annotation.
- Predicates combine with short-circuiting `and(a, b)`, `or(a, b)`, and `not(a)` (or `PredicateExt::{and, or, not}`), and matchers combine via `MatcherExt::when(predicate)` and `MatcherExt::or_else_match(other)`.
- Multi-command enums derive `#[derive(BotCommands)]` and route via `bot_commands::<Cmd>()` / `bot_commands_for::<Cmd>("bot_name")`.
- Single-argument `FromStr` commands use `command_args::<T>("limit")` / `command_args_for::<T>("limit", "bot_name")` paired with `Router::on_result(matcher, ok_handler, usage_reply(...))`:
  - `/limit 5` passes `5` to the handler.
  - `/limit`, `/limit abc`, and `/limit 5 extra` reply with usage guidance without mutating session state.
  - `/limit@other_bot 5` passes through untouched.

## 4. Middleware, per-update scope, and typed grants

- **Services (`Provides<T>` / `Res<T>`):** live for the lifetime of the app; adding a new service in another module does not alter existing handlers.
- **Sessions (`State<S>`):** live per actor key across messages.
- **Per-update facts (`TurnScope`) and proofs (`Grant<T>`):** live only within one update. `Grant<T>` is `!Sync` and `!Clone` with a private payload accessed via `grant.get()` or `Deref`, so attempting to store a `Grant<T>` inside a session fails to compile.
- **Early pre-actor filters (`Registry::early_filter`):** execute before spawning an actor, loading a session, extracting keys, or durable polling admission; `EarlyAction::Stop` aborts immediately.
- **Role checks & group guards (`RoleChecker`, `RoleGuardLayer`):** cached/fresh `getChatMember` checks integrate directly with `Router::layer` and `Router::authorize`.
- **Command menus & `allowed_updates`:** `allowed_updates` is inferred statically by default (preserving opt-in `chat_member`/`message_reaction`/`message_reaction_count` even alongside opaque matchers); `setMyCommands` is opt-in via `Polling::sync_commands(...)` or `WebhookHandle::setup_with_commands(...)` and fails startup before `on_start`.

## 5. Companion crate mapping

| Telega capability | Relega crate / module |
| --- | --- |
| Core types & Bot API client | [`relega-telegram-types`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md) & [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) (Bot API 10.5, all 194 methods, all 29 update kinds) |
| Persistent flows & live-message dialogs | [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) (`Flow`, `FlowRegistry`, `Dialog`, `dialog!`, 9 widgets, nested subdialogs) |
| Storage backends (memory, SQLite, Postgres, Redis/Valkey) | [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md), [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md), [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md), [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md) |
| Polling, webhooks & outbound queue | [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) & [`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md) |
| Localization (`i18n`) | [`relega-i18n`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md) |
| Mini Apps `initData` verification | [`relega-telegram-webapp`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/README.md) |
| Offline testing & dialog snapshots | [`relega-testing`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) (`conversation()`, `DialogDriver`, `insta` frames & graphs) |

## 6. API notes for Rust bot authors

- **`Routable for Update`:** `Update::message(&self)` exposes `&Update` so a single `Router` can match all 29 update kinds (callbacks, inline queries, reactions, payments, widgets) alongside messages. Use `on_message(|msg| ...)` for message-only predicates.
- **Typed matchers:** helpers such as `command`, `text`, and `photo` return typed matcher structs carrying static `PluginMeta` (`allowed_updates` and command descriptions). Direct helper checks use `.match_message(&msg)` (for example `command("media").match_message(&msg)`).
- **`Grant<G>` encapsulation:** `Grant<G>` keeps its inner value private (`!Sync`, `!Clone`) to prevent moving authorization proofs into `S: Sync` sessions; access via `Deref` (`admin.collection_id`) or `admin.get()`.
- **`Polling::start`:** returns synchronously (`Result<Running<_>, ConfigError>`) and preserves `Status::Starting` and `on_stop` failure reporting; `Execute<SetMyCommands> + Execute<DeleteMyCommands>` bounds apply only when `.sync_commands(...)` is explicitly called.
