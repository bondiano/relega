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

Оба фрагмента ниже образуют один модуль. Матчер `business_message` передаёт обработчику `Message`, а экстрактор `Incoming` предоставляет исходный `Update` для `resolve`.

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

fn program(api: Telegram) -> impl Program<(), BotError, Deps> {
    let businesses = BusinessConnections::new();
    let deps = Deps { api, businesses: businesses.clone() };

    Bot::new(deps)
        .plugin(BusinessConnectionsPlugin::new(businesses))
        .plugin(Router::new().on(business_message, on_business_msg))
}
```

## Получение контекста подключения и проверка `BusinessBotRights`

После перезапуска бота `business_message` может прийти раньше свежего апдейта `business_connection`. Функция `relega::telegram::business::resolve` сначала проверяет кеш `BusinessConnections`, а при промахе запрашивает `getBusinessConnection` и сохраняет результат:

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

Выбирайте `by_chat_and_sender`, если обычная переписка и бизнес-чаты должны хранить независимое состояние. Для бизнес-сообщений этот селектор включает `business_connection_id` в `SessionKey::Business`. Селектор `by_chat` возвращает только числовой ID чата и объединяет сессии с одинаковым ID, даже если подключения разные.
