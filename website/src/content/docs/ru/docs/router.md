---
title: "Роутер и команды"
description: "Router выбирает обработчик для каждого входящего обновления. Он реализует трейт Plugin, компонуется статически без накладных расходов на динамическую диспетчеризацию (Box<dyn…"
---

[`Router`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs) выбирает обработчик для каждого входящего обновления. Он реализует трейт [`Plugin`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs), компонуется статически без накладных расходов на динамическую диспетчеризацию (`Box<dyn Plugin>` не требуется) и работает одинаково и с Telegram `Update`, и с пользовательскими событиями приложения.

## Маршрутизация в порядке объявления

В отличие от фреймворков, раскладывающих маршруты по неявным корзинам приоритетов, Relega проверяет каждый маршрут, подключённый подроутер и плагин **строго в порядке объявления: побеждает первое совпавшее правило**.

![Конвейер диспетчеризации обновлений: early_filter, WaitSlot, Router в порядке объявления, authorize и FlowRegistry](/relega/diagrams/d2/08-update-dispatch-router.svg)

Если читать схему сверху вниз:
1. `early_filter` отбрасывает ненужные обновления ещё до запуска задачи актора и загрузки сессии.
2. Активный `WaitSlot` получает обновление первым, если только `telegram_wait_bypass` не пропускает свежую команду или платёжный запрос дальше в роутер.
3. `Router` обходит маршруты в порядке объявления; `.authorize(...)` выдаёт `Grant<T>` при `Allow` или окончательно останавливает диспетчеризацию при `Deny`.
4. Любое обновление, вернувшее `Change::Pass`, доходит до подключённых ниже по конвейеру плагинов `FlowRegistry` и `Dialog`.

Каждый фрагмент со сборкой роутера поместите в отдельную функцию.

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

:::note[Важно]
Всегда объявляйте узкие матчеры (`bot_commands`, `exact`, `prefix`, `callback_data`) **выше** перехватывающих всё подряд вроде `text` или `fallback`. Если поставить `.on(text, ...)` перед `.on(exact("ping"), ...)`, правило `"ping"` окажется перекрыто.
:::

Каждый обработчик возвращает `Result<Change<S>, E>` (или `BotResult<S>` из `relega::telegram::prelude::*`):

- `Ok(Change::Handled)`: остановить диспетчеризацию и оставить сессию актора без изменений.
- `Ok(Change::Set(next_state))`: остановить диспетчеризацию и сохранить `next_state` как новую сессию актора.
- `Ok(Change::Pass)` передаёт обновление следующему **плагину**. Роутер уже выбрал один маршрут и не проверяет оставшиеся правила этого же роутера.

## Матчеры и булева композиция

Встроенные матчеры единообразно работают с `&Update` и покрывают все 29 типов обновлений Bot API. Комбинируйте матчеры и предикаты напрямую операторами `&`, `|` и `!`:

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

### Основные встроенные матчеры

| Категория | Матчеры и предикаты |
| --- | --- |
| **Текст** | `text`, `exact("...")`, `prefix("...")`, `suffix("...")`, `substring("...")`, `regex("...")` (`feature = "regex"`), `caption` |
| **Команды** | `bot_commands::<Cmd>()`, `bot_commands_for::<Cmd>("bot")`, `command("start")`, `commands(["help", "about"])`, `command_args::<T>("limit")`, `deep_link_start()` |
| **Коллбеки** | `callback_data::<MyCb>()`, `callback_codec(codec)`, `callback(\|data\| (data == "exact").then_some(()))`, `callback_prefix("ord:")`, `callback_query` |
| **Медиа** | `photo`, `album` (собранные медиагруппы), `document`, `video`, `voice`, `audio`, `animation`, `sticker`, `has_media`, `has_entity`, `has_caption_entity`, `has_spoiler` |
| **Чаты и фильтры** | `private`, `group`, `supergroup`, `channel`, `allow_chats([...])`, `allow_users([...])`, `is_reply`, `is_forward`, `is_topic`, `in_topic(id)`, `is_via_bot` |
| **Специальные обновления** | `inline_query`, `chosen_inline_result`, `pre_checkout_query`, `shipping_query`, `successful_payment`, `purchased_paid_media`, `message_reaction`, `reaction_emoji`, `chat_member_transition`, `my_chat_member_transition`, `chat_join_request`, `business_connection`, `business_message`, `widget_query`, `shared_widget_query`, `stopped_message_generation`, `web_app_data` |
| **Пользовательские** | `on_message(\|msg\| ...)` (предикат только по сообщению с выведенным типом `&Message`), `fallback`, `unknown` |

### Расширения моделей (`relega::telegram::extensions`)

Обработчики, работающие напрямую с `Message`, `User` или `Chat`, могут импортировать `UserExt`, `ChatExt` и `MessageExt` (входят в `relega::telegram::prelude::*`):

- `user.full_name()` и `user.mention_html()`
- `chat.title_or_name()`, `chat.is_private()`, `chat.is_supergroup()`
- `msg.link()` (собирает ссылки `t.me/<username>/<id>`, `t.me/c/<id>/<msg>` и URL форумных веток с `message_thread_id`) и `msg.community_event()`

## Типизированные команды и автофильтрация `@bot`

Выведите `#[derive(BotCommands)]`, чтобы объединить парсинг команд, валидацию аргументов, алиасы и описания для `setMyCommands` в одном перечислении:

```rust
use relega::telegram::prelude::*;

#[derive(BotCommands, Debug, PartialEq, Eq)]
enum Cmd {
    /// Запустить бота
    #[command(alias = "h")]
    Start,
    /// Задать максимум элементов на странице
    Limit(u32),
    /// Переключить язык (необязательный аргумент)
    Lang(Option<String>),
    /// Разослать остаток строки
    #[command(rest)]
    Say(String),
    /// Внутренняя команда, скрытая из меню Telegram
    #[command(hide)]
    DebugDump,
}
```

- **Ошибки аргументов:** сочетайте `.on(bot_commands::<Cmd>(), ok_handler)` со слоем `.layer(default_command_usage_layer())`, чтобы при неверных аргументах бот автоматически отвечал подсказкой по синтаксису, не меняя состояние сессии. Для собственной обработки ошибок используйте `.on_result(bot_commands::<Cmd>(), ok_handler, err_handler)`.
- **Команды с одним аргументом:** `command_args::<u32>("limit")` в паре с `usage_reply(...)` подходит для отдельных команд без объявления enum.
- **Автоматическая фильтрация `@bot` в группах:** `Polling`, `WebhookHandle::setup` и `Actors::set_bot_info` передают `BotFullInfo` в `TurnScope` каждого хода. Матчеры `command("help")` и `bot_commands::<Cmd>()` автоматически принимают `/help@this_bot` (включая `active_usernames`) и игнорируют `/help@other_bot`.

## Статический `allowed_updates` и синхронизация `setMyCommands`

Каждый встроенный матчер и `Plugin` объявляет обрабатываемые типы обновлений и описания команд через `Program::metadata()`:

- **Автоматический `allowed_updates`:** `Polling` и `WebhookHandle::setup` статически выводят `allowed_updates` из собранного `Bot`, сохраняя opt-in типы `chat_member`, `message_reaction` и `message_reaction_count` даже при наличии непрозрачных пользовательских плагинов. Явно переопределить список можно через `.allowed_updates(...)`, а дополнить через `.extra_allowed_updates(...)`.
- **Синхронизация меню при запуске:** вызовите `.sync_commands()` у `PollingApp` (либо `Polling::sync_commands(CommandSyncConfig::new())` / `WebhookHandle::setup_with_commands(...)`), чтобы опубликовать `setMyCommands` на старте до `on_start`. Поддерживаются отдельные меню по областям (`AllPrivateChats`, `AllGroupChats` и т. д.) и локализованные описания через `CommandLocalizer` (например, `relega_i18n::Catalog`). Ошибка синхронизации меню сразу прерывает запуск.

## Монтирование, скоупы, middleware и гарды

Разбивайте крупные боты на модульные подроутеры и плагины:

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

- **Именованные скоупы:** `.scope("billing", |_| child)` (или `child.named("billing")`) записывает `RouteMatch` (`group_path`, `leaf`, `handler`) в `TurnScope` и спаны `tracing`.
- **Middleware (`Router::layer`):** оборачивает только совпавшие маршруты; слои выполняются снаружи внутрь. Среди встроенных слоёв есть `auto_callback_answer()`, `default_command_usage_layer()`, `RateLimitLayer` (ограничение флуда по ключу), `RoleGuardLayer` (через [`RoleChecker`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/roles.rs) с настраиваемым TTL-кешем `getChatMember`), `CatchPanicLayer` и `TimeoutLayer`.
- **Авторизация (`.authorize(check, on_deny)`):** выдаёт доказательство [`Grant<T>`](/relega/ru/docs/dependency-injection/#доказательства-прав-через-grantt) (`!Sync`, `!Clone`) для нижестоящих обработчиков. Отказ **терминален** и никогда не проваливается в следующие маршруты.
- **Ранние фильтры до актора (`Registry::early_filter`):** выполняются до создания актора, загрузки сессии и записи в durable-хранилище. Возврат `EarlyAction::Stop` отбрасывает лишний трафик на входе.

## Пользовательские события вне Telegram

`Router::for_event()` маршрутизирует любое событие приложения, реализующее [`Routable`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs). Примеры для WebSocket и Discord на той же модели роутера и сцен смотрите в главе [Переносимые агенты без Telegram](/relega/ru/docs/portable-agents/).
