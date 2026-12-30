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

let businesses = BusinessConnections::new();
let deps = Deps {
    api,
    businesses: businesses.clone(),
};

let program = Bot::new(deps)
    .plugin(BusinessConnectionsPlugin::new(businesses))
    .plugin(router);
```

## Resolving Connections & Checking `BusinessBotRights`

After a restart, a `business_message` may arrive before a fresh `business_connection` event. Use `relega::telegram::business::resolve` to read from `BusinessConnections` first and lazily fall back to `getBusinessConnection` on cache miss:

```rust
use relega::telegram::business;
use relega::telegram::prelude::*;
use relega::telegram::router::{business_connection, business_message, deleted_business_messages};

async fn on_business_msg(
    Res(cache): Res<BusinessConnections>,
    Res(api): Res<Telegram>,
    ctx: Ctx,
) -> BotResult<Session> {
    let Some(biz) = business::resolve(&cache, &api, ctx.update()).await? else {
        return Ok(Change::Pass);
    };

    // Never reply when the business owner disabled the connection or revoked reply permission
    if !biz.can_reply() {
        return Ok(Change::Handled);
    }

    // Avoid echoing messages sent by the business owner themselves
    if let Some(sender) = ctx.user()
        && biz.is_owner(sender.id)
    {
        return Ok(Change::Handled);
    }

    // Mark the incoming message as read when permission is granted
    if biz.can_read_messages()
        && let Some(msg) = ctx.update().business_message.as_deref()
    {
        business::read_message(&api, &biz, msg.chat.id, msg.message_id).await?;
    }

    // `ctx.answer(...)` automatically carries `business_connection_id` from `ChatTarget`
    ctx.answer("Thanks for reaching out! Our team will reply shortly.")
        .await?;
    Ok(Change::Handled)
}

let router = Router::new()
    .on(business_connection, on_connection_changed)
    .on(business_message, on_business_msg)
    .on(deleted_business_messages, on_deleted_messages);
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

Relega's built-in session selectors (`by_chat_and_sender`, `by_chat`) automatically include `business_connection_id` in the actor's `SessionKey`. If a customer talks to your bot both directly in a private chat and inside a connected business chat, the two conversations run in **separate actors** with independent session state and never overwrite each other.
