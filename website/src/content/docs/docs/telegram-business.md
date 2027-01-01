---
title: "Telegram Business"
description: "Connect your Relega bot to Telegram Business accounts with passive BusinessConnections caching, BusinessBotRights checks, automatic business_connection_id propagation, and read/delete helpers."
sidebar:
  label: "Telegram Business"
---

Telegram Business lets users connect a bot to their business account so the bot can read, reply to, and manage private chats on the business owner's behalf. Relega supports Telegram Business natively across routing, session isolation, `ChatTarget` propagation, and [`relega::telegram::business`](https://github.com/bondiano/relega/blob/main/src/telegram/business.rs).

## Enabling Telegram Business for Your Bot

1. Open `@BotFather`, select your bot, and enable **Business Mode** under **Bot Settings**.
2. A Telegram Business user connects your bot in **Settings → Telegram Business → Chatbots**, selecting which chats the bot handles and which permissions (`BusinessBotRights`) it receives.
3. Telegram starts delivering four specialized update types whenever your router matches them (inferred automatically into `allowed_updates`):
   - `business_connection` — connection created, permissions updated, or disconnected (`is_enabled == false`)
   - `business_message` — new incoming message in a managed business chat
   - `edited_business_message` — edited message in a managed business chat
   - `deleted_business_messages` — batch of deleted message IDs in a managed business chat

## Caching Connections with `BusinessConnectionsPlugin`

The next two snippets form one module. The `business_message` matcher supplies a `Message`, and the `Incoming` extractor provides the original `Update` for `resolve`.

Store [`BusinessConnections`](https://github.com/bondiano/relega/blob/main/crates/core/src/business.rs) in your `Deps` struct (`Provides<BusinessConnections>`) and mount `BusinessConnectionsPlugin::new(connections)` early in your `Bot` plugin chain. It passively upserts every `business_connection` update into an in-memory `RwLock` cache and returns `Change::Pass` so your own routes still observe connection changes:

```rust
use relega::bot::{Bot, Provides};
use relega::telegram::prelude::*;

#[derive(Clone)]
struct Deps {
    api: Telegram,
    businesses: BusinessConnections,
}

impl Provides<Telegram> for Deps {
    fn provide(&self) -> &Telegram {
        &self.api
    }
}

impl Provides<BusinessConnections> for Deps {
    fn provide(&self) -> &BusinessConnections {
        &self.businesses
    }
}

fn program(api: Telegram) -> impl Program<(), BotError, Deps> {
    let businesses = BusinessConnections::new();
    let deps = Deps { api, businesses: businesses.clone() };

    Bot::new(deps)
        .plugin(BusinessConnectionsPlugin::new(businesses))
        .plugin(Router::new().on(business_message, on_business_msg))
}
```

## Resolving Connections & Checking `BusinessBotRights`

After a restart, a `business_message` may arrive before a fresh `business_connection` event. Use `relega::telegram::business::resolve` to read from `BusinessConnections` first and lazily fall back to `getBusinessConnection` on cache miss:

```rust
use relega::telegram::business;
use relega::telegram::router::business_message;

struct Incoming(Update);

impl FromContext<(), Deps> for Incoming {
    fn from_context(_: &Context<'_, (), Deps>, update: &Update) -> Self {
        Self(update.clone())
    }
}

async fn on_business_msg(
    msg: Message,
    Incoming(update): Incoming,
    Res(cache): Res<BusinessConnections>,
    ctx: Ctx,
) -> BotResult {
    let Some(biz) = business::resolve(&cache, ctx.api(), &update).await? else {
        return Ok(Change::Pass);
    };

    if !biz.can_reply() || msg.from.as_ref().is_some_and(|user| biz.is_owner(user.id)) {
        return Ok(Change::Handled);
    }

    if biz.can_read_messages() {
        business::read_message(ctx.api(), &biz, msg.chat.id, msg.message_id).await?;
    }

    ctx.answer("Thanks for reaching out! Our team will reply shortly.").await?;
    Ok(Change::Handled)
}
```

### Available `Business` Permission Helpers

| Helper | Meaning |
| --- | --- |
| `biz.id()` | The wire `business_connection_id` string |
| `biz.owner()` / `biz.is_owner(user_id)` | Inspect or match the business account owner |
| `biz.is_enabled()` | `true` while the connection is active |
| `biz.can_reply()` | Connection enabled and `rights.can_reply == Some(true)` |
| `biz.can_read_messages()` | Connection enabled and `rights.can_read_messages == Some(true)` |
| `biz.can_delete_sent_messages()` | Connection enabled and `rights.can_delete_sent_messages == Some(true)` |
| `biz.can_delete_all_messages()` | Connection enabled and `rights.can_delete_all_messages == Some(true)` |
| `biz.can(\|r\| r.can_edit_name)` | Generic check against any field on `BusinessBotRights` |

## Automatic `business_connection_id` Propagation

Every outgoing helper built on `ChatTarget` / `EditTarget` automatically carries `business_connection_id` from the incoming business update:

- `ctx.answer(...)`, `ctx.reply(...)`, `ctx.edit_text(...)`, `ctx.send_chat_action(...)`
- `SendMessage::to_target(&target, ...)` / `SendPhoto::to_target(...)` / `SendMediaGroup::to_target(...)` / `SendChatAction::to_target(...)`
- `EditMessageText::for_target(&edit_target, ...)` / `EditMessageReplyMarkup::for_target(...)`
- `business::read_message(&api, &biz, chat_id, message_id)` and `business::delete_messages(&api, &biz, ids)`

## Session Isolation for Business Chats

Use `by_chat_and_sender` to isolate direct conversations from business chats. For business messages it includes `business_connection_id` in `SessionKey::Business`. The `by_chat` selector returns only the numeric chat ID, so connections sharing that ID share a session.
