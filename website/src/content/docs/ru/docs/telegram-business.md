---
title: "Telegram Business"
description: "Работа бота Relega с бизнес-аккаунтами Telegram: пассивный кеш BusinessConnections, проверки прав BusinessBotRights, автоматическая передача business_connection_id и хелперы чтения и удаления сообщений."
sidebar:
  label: "Telegram Business"
---

Telegram Business позволяет пользователю подключить бота к своему бизнес-аккаунту, чтобы бот читал сообщения, отвечал клиентам и управлял личными чатами от имени владельца. Relega поддерживает Telegram Business на уровне маршрутизации, изоляции сессий, передачи `ChatTarget` и модуля [`relega::telegram::business`](https://github.com/bondiano/relega/blob/main/src/telegram/business.rs).

## Подключение режима Telegram Business

1. Откройте `@BotFather`, выберите своего бота и включите **Business Mode** в разделе **Bot Settings**.
2. Владелец бизнес-аккаунта подключает бота в **Settings -> Telegram Business -> Chatbots**, выбирает нужные чаты и выдаёт права (`BusinessBotRights`).
3. Когда роутер подписывается на соответствующие матчеры, Telegram начинает доставлять четыре вида апдейтов (они автоматически попадают в `allowed_updates`):
   - `business_connection`: создание подключения, обновление прав или отключение (`is_enabled == false`)
   - `business_message`: новое входящее сообщение в управляемом бизнес-чате
   - `edited_business_message`: отредактированное сообщение в бизнес-чате
   - `deleted_business_messages`: список удалённых сообщений в бизнес-чате

## Кеширование подключений через `BusinessConnectionsPlugin`

Положите [`BusinessConnections`](https://github.com/bondiano/relega/blob/main/crates/core/src/business.rs) в структуру зависимостей `Deps` (`Provides<BusinessConnections>`) и подключите `BusinessConnectionsPlugin::new(connections)` в начале цепочки плагинов `Bot`. Плагин обновляет потокобезопасный кеш при каждом апдейте `business_connection` и возвращает `Change::Pass`, пропуская событие дальше к вашим маршрутам:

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

## Получение контекста подключения и проверка `BusinessBotRights`

После перезапуска бота `business_message` может прийти раньше свежего апдейта `business_connection`. Функция `relega::telegram::business::resolve` сначала проверяет кеш `BusinessConnections`, а при промахе запрашивает `getBusinessConnection` и сохраняет результат:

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

    // Не отвечать, если подключение отключено или отозвано право на ответы
    if !biz.can_reply() {
        return Ok(Change::Handled);
    }

    // Не отвечать на собственные сообщения владельца бизнес-аккаунта
    if let Some(sender) = ctx.user()
        && biz.is_owner(sender.id)
    {
        return Ok(Change::Handled);
    }

    // Отметить входящее сообщение прочитанным, если выдано право
    if biz.can_read_messages()
        && let Some(msg) = ctx.update().business_message.as_deref()
    {
        business::read_message(&api, &biz, msg.chat.id, msg.message_id).await?;
    }

    // `ctx.answer(...)` автоматически передаст `business_connection_id` из `ChatTarget`
    ctx.answer("Спасибо за обращение! Команда скоро ответит.")
        .await?;
    Ok(Change::Handled)
}

let router = Router::new()
    .on(business_connection, on_connection_changed)
    .on(business_message, on_business_msg)
    .on(deleted_business_messages, on_deleted_messages);
```

### Методы проверки прав на `Business`

| Метод | Назначение |
| --- | --- |
| `biz.id()` | Строковый идентификатор `business_connection_id` |
| `biz.owner()` / `biz.is_owner(user_id)` | Доступ к владельцу бизнес-аккаунта и проверка его ID |
| `biz.is_enabled()` | `true`, пока подключение активно |
| `biz.can_reply()` | Подключение активно и `rights.can_reply == Some(true)` |
| `biz.can_read_messages()` | Подключение активно и `rights.can_read_messages == Some(true)` |
| `biz.can_delete_sent_messages()` | Подключение активно и `rights.can_delete_sent_messages == Some(true)` |
| `biz.can_delete_all_messages()` | Подключение активно и `rights.can_delete_all_messages == Some(true)` |
| `biz.can(\|r\| r.can_edit_name)` | Проверка любого поля `BusinessBotRights` |

## Автоматическая передача `business_connection_id`

Все исходящие хелперы поверх `ChatTarget` и `EditTarget` автоматически подставляют `business_connection_id` из входящего бизнес-апдейта:

- `ctx.answer(...)`, `ctx.reply(...)`, `ctx.edit_text(...)`, `ctx.send_chat_action(...)`
- `SendMessage::to_target(&target, ...)`, `SendPhoto::to_target(...)`, `SendMediaGroup::to_target(...)`, `SendChatAction::to_target(...)`
- `EditMessageText::for_target(&edit_target, ...)`, `EditMessageReplyMarkup::for_target(...)`
- `business::read_message(&api, &biz, chat_id, message_id)` и `business::delete_messages(&api, &biz, ids)`

## Изоляция сессий в бизнес-чатах

Встроенные селекторы ключей (`by_chat_and_sender`, `by_chat`) автоматически включают `business_connection_id` в `SessionKey`. Если клиент общается с вашим ботом одновременно в обычном личном чате и внутри подключённого бизнес-чата, эти две переписки обрабатываются **разными акторами** с независимым состоянием и не перезаписывают друг друга.
