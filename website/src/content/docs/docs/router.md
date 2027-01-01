---
title: "Router & Commands"
description: "Router decides which handler runs for each incoming update. It implements Plugin, composes statically with zero dynamic dispatch overhead (Box<dyn Plugin> is never required)…"
---

[`Router`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs) decides which handler runs for each incoming update. It implements [`Plugin`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs), composes statically with zero dynamic dispatch overhead (`Box<dyn Plugin>` is never required), and works over both Telegram `Update`s and custom application events.

## Declaration-order routing

Unlike frameworks that sort routes into implicit priority buckets, Relega evaluates every route, mounted sub-router, and plugin **strictly in declaration order — the first matching rule wins**.

![Update dispatch pipeline: early_filter, WaitSlot, declaration-order Router, authorize, and FlowRegistry](/relega/diagrams/d2/08-update-dispatch-router.svg)

Reading the graph top to bottom:
1. `early_filter` drops unwanted updates before an actor task or session load even starts.
2. An armed `WaitSlot` gets first claim unless `telegram_wait_bypass` passes a fresh command or payment query through to the router.
3. `Router` walks routes in declaration order; `.authorize(...)` mints a `Grant<T>` on `Allow` or stops dispatch terminally on `Deny`.
4. Any update returning `Change::Pass` reaches mounted `FlowRegistry` / `Dialog` plugins further down the pipeline.

Each snippet that builds a router belongs inside a separate function.

```rust
use relega::telegram::prelude::*;

async fn ping(_: Text, ctx: Ctx) -> BotResult {
    ctx.answer("pong").await?;
    Ok(Change::Handled)
}

async fn fallback(Text(body): Text, ctx: Ctx) -> BotResult {
    ctx.answer(body).await?;
    Ok(Change::Handled)
}

let router = Router::<(), BotError, Telegram>::new()
    .on(exact("ping"), ping)
    .on(text, fallback);
```

:::note[Important]
Always declare specific matchers (`bot_commands`, `exact`, `prefix`, `callback_data`) **above** catch-all matchers such as `text` or `fallback`. Putting `.on(text, ...)` before `.on(exact("ping"), ...)` shadows `"ping"`.
:::

Every handler returns `Result<Change<S>, E>` (or `BotResult<S>` via `relega::telegram::prelude::*`):

- `Ok(Change::Handled)` — stop dispatch; leave the actor's session unchanged.
- `Ok(Change::Set(next_state))` — stop dispatch and commit `next_state` as the actor's new session.
- `Ok(Change::Pass)` passes the update to the next **plugin**. Once a router selects a route, it does not try the remaining rules in that router.

## Matchers and boolean composition

Built-in matchers operate uniformly over `&Update` and cover all 29 Bot API update kinds. Combine matchers and predicates directly with `&`, `|`, and `!`:

```rust
use relega::telegram::prelude::*;
use relega::telegram::model::ChatMemberUpdated;
use relega::telegram::router::is_reply;

let router = Router::<(), BotError, Telegram>::new()
    .on((command("a") | command("b")) & !is_reply(), |_: Command| async {
        Ok(Change::Handled)
    })
    .on(text() & private(), |_: Text| async { Ok(Change::Handled) })
    .on(prefix("order:") & group(), |_: Text| async { Ok(Change::Handled) })
    .on(
        chat_member_transition(ChatMemberTransitions::JOIN | ChatMemberTransitions::PROMOTED),
        |_: ChatMemberUpdated| async { Ok(Change::Handled) },
    );
```

### Common built-in matchers

| Category | Matchers & predicates |
| --- | --- |
| **Text** | `text`, `exact("...")`, `prefix("...")`, `suffix("...")`, `substring("...")`, `regex("...")` (`feature = "regex"`), `caption` |
| **Commands** | `bot_commands::<Cmd>()`, `bot_commands_for::<Cmd>("bot")`, `command("start")`, `commands(["help", "about"])`, `command_args::<T>("limit")`, `deep_link_start()` |
| **Callbacks** | `callback_data::<MyCb>()`, `callback_codec(codec)`, `callback(\|data\| (data == "exact").then_some(()))`, `callback_prefix("ord:")`, `callback_query` |
| **Media** | `photo`, `album` (assembled media groups), `document`, `video`, `voice`, `audio`, `animation`, `sticker`, `has_media`, `has_entity`, `has_caption_entity`, `has_spoiler` |
| **Chats & filters** | `private`, `group`, `supergroup`, `channel`, `allow_chats([...])`, `allow_users([...])`, `is_reply`, `is_forward`, `is_topic`, `in_topic(id)`, `is_via_bot` |
| **Specialized updates** | `inline_query`, `chosen_inline_result`, `pre_checkout_query`, `shipping_query`, `successful_payment`, `purchased_paid_media`, `message_reaction`, `reaction_emoji`, `chat_member_transition`, `my_chat_member_transition`, `chat_join_request`, `business_connection`, `business_message`, `widget_query`, `shared_widget_query`, `stopped_message_generation`, `web_app_data` |
| **Custom** | `on_message(\|msg\| ...)` (message-only predicate with inferred `&Message` type), `fallback`, `unknown` |

### Model extensions (`relega::telegram::extensions`)

Handlers working directly with `Message`, `User`, or `Chat` can import `UserExt`, `ChatExt`, and `MessageExt` (included in `relega::telegram::prelude::*`):

- `user.full_name()` and `user.mention_html()`
- `chat.title_or_name()`, `chat.is_private()`, `chat.is_supergroup()`
- `msg.link()` (builds `t.me/<username>/<id>`, `t.me/c/<id>/<msg>`, and forum `message_thread_id` URLs) and `msg.community_event()`

## Typed commands and automatic `@bot` filtering

Derive `#[derive(BotCommands)]` to unify command parsing, argument validation, aliases, and `setMyCommands` descriptions in one enum:

```rust
use relega::telegram::prelude::*;

#[derive(BotCommands, Debug, PartialEq, Eq)]
enum Cmd {
    /// Start the bot
    #[command(alias = "h")]
    Start,
    /// Set maximum items per page
    Limit(u32),
    /// Switch language (optional argument)
    Lang(Option<String>),
    /// Broadcast the rest of the line
    #[command(rest)]
    Say(String),
    /// Internal command hidden from Telegram's menu
    #[command(hide)]
    DebugDump,
}
```

- **Usage errors:** pair `.on(bot_commands::<Cmd>(), ok_handler)` with `.layer(default_command_usage_layer())` so invalid arguments automatically reply with usage guidance without mutating session state — or use `.on_result(bot_commands::<Cmd>(), ok_handler, err_handler)` for custom error handling.
- **Single-argument commands:** `command_args::<u32>("limit")` pairs with `usage_reply(...)` for standalone commands without defining an enum.
- **Automatic `@bot` filtering in groups:** `Polling`, `WebhookHandle::setup`, and `Actors::set_bot_info` seed `BotFullInfo` into each turn's `TurnScope`. `command("help")` and `bot_commands::<Cmd>()` automatically accept `/help@this_bot` (including `active_usernames`) and ignore `/help@other_bot`.

## Static `allowed_updates` and `setMyCommands` sync

Every built-in matcher and `Plugin` declares its handled update kinds and command descriptions via `Program::metadata()`:

- **Automatic `allowed_updates`:** `Polling` and `WebhookHandle::setup` infer `allowed_updates` statically from your assembled `Bot`, preserving opt-in `chat_member`, `message_reaction`, and `message_reaction_count` kinds even alongside opaque custom plugins. Override explicitly with `.allowed_updates(...)` or append with `.extra_allowed_updates(...)`.
- **Startup menu sync:** call `.sync_commands()` on `PollingApp` (or `Polling::sync_commands(CommandSyncConfig::new())` / `WebhookHandle::setup_with_commands(...)`) to publish `setMyCommands` at startup before `on_start`. Supports per-scope menus (`AllPrivateChats`, `AllGroupChats`, etc.) and localized descriptions via `CommandLocalizer` (such as `relega_i18n::Catalog`). Menu sync failure aborts startup immediately.

## Mounting, scopes, middleware, and guards

Organize large bots into modular sub-routers and plugins:

```rust
use relega::telegram::prelude::*;

async fn help(_: Command, ctx: Ctx) -> BotResult {
    ctx.answer("Visit the billing page for invoice status.").await?;
    Ok(Change::Handled)
}

let billing = Router::<(), BotError, Telegram>::new()
    .on(command("help"), help)
    .run_if(private);

let app = Router::new()
    .scope("billing", |_| billing)
    .on(text, |_: Text| async { Ok(Change::Pass) })
    .layer(auto_callback_answer());
```

- **Named scopes:** `.scope("billing", |_| child)` (or `child.named("billing")`) records `RouteMatch` (`group_path`, `leaf`, `handler`) inside `TurnScope` and `tracing` spans.
- **Middleware (`Router::layer`):** wraps matched routes only; layers execute outside-in. Built-in layers include `auto_callback_answer()`, `default_command_usage_layer()`, `RateLimitLayer` (per-key flood control), `RoleGuardLayer` (via [`RoleChecker`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/roles.rs) with configurable `getChatMember` TTL cache), `CatchPanicLayer`, and `TimeoutLayer`.
- **Authorization (`.authorize(check, on_deny)`):** mints a `!Sync`, `!Clone` [`Grant<T>`](/relega/docs/dependency-injection/#capability-proofs-with-grantt) proof for downstream handlers; denial is **terminal** and never falls through to lower routes.
- **Pre-actor early filters (`Registry::early_filter`):** run before spawning an actor, loading a session, or durable admission. Returning `EarlyAction::Stop` drops unwanted traffic at the edge.

## Custom non-Telegram events

`Router::for_event()` routes any application event implementing [`Routable`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs). See [Portable Agents](/relega/docs/portable-agents/) for WebSocket and Discord examples using the same router and scene model.
