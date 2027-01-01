---
title: "Bot API 10.5"
slug: ru/docs/bot-api-10.5
description: "Relega нацелена на Telegram Bot API 10.5. Все 426 моделей данных, 194 типизированных запроса, 997 параметров, таблица идемпотентности методов (с консервативным умолчанием…"
---

Relega нацелена на **Telegram Bot API 10.5**. Все 426 моделей данных, 194 типизированных запроса, 997 параметров, таблица идемпотентности методов (с консервативным умолчанием fail-closed) и разбор всех 29 вариантов `Update` генерируются напрямую из вендорной спецификации [`codegen/telegram/api.json`](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json) и проверяются в CI командами `cargo relega api-check` и `cargo relega codegen --check`.

## Нативный стриминг черновиков (`sendMessageDraft` и `sendRichMessageDraft`)

Bot API 10.5 добавляет нативный стриминг черновиков: сообщения плавно обновляются на клиенте без риска упереться в лимиты `editMessageText`, а пользователь может остановить генерацию прямо во время вывода через `stopped_message_generation`.

Подключите [`DraftRegistry`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/draft.rs) через `Registry::with_draft_registry(...)`, чтобы входящие обновления `StoppedMessageGeneration` отменяли активные стримы **до** попадания в почтовый ящик (mailbox) актора чата. Так обработчик не попадает в дедлок, пока продолжает стримить ответ:

![Последовательность нативного стриминга черновиков Bot API 10.5 и отмены до mailbox](/relega/diagrams/d2/10-draft-streaming.svg)

Как схема избегает дедлока: пока актор чата удерживает собственный ход в mailbox и отправляет дельты `sendMessageDraft` каждые 250 мс, `Registry` перехватывает `stopped_message_generation` на входе и сразу подаёт сигнал в `DraftRegistry`, не дожидаясь очереди mailbox.

Включите фичу `tokio` у `relega` и запустите реестр в рантайме Tokio. Передайте полученный `actors` в polling или webhook.

Задайте `BOT_TOKEN`. Каждый фрагмент настройки поместите в функцию, которая возвращает `Result<(), Box<dyn std::error::Error + Send + Sync>>`, и завершите её выражением `Ok(())`.

```rust
use relega::telegram::prelude::*;
use relega::telegram::client::stream::{DraftTarget, chunks_from_vec, stream_draft};
use relega::runtime::{DraftRegistry, Registry, TokioStreamClock};

async fn draft(_: Command, Res(drafts): Res<DraftRegistry>, ctx: Ctx) -> BotResult {
    let Some(ChatId::Id(chat_id)) = ctx.chat_id() else {
        return Ok(Change::Pass);
    };
    let active = drafts.start(DraftTarget::new(*chat_id));
    let chunks = chunks_from_vec(vec!["Hello".into(), " world!".into()]);
    stream_draft(
        ctx.api(),
        active.target(),
        chunks,
        &TokioStreamClock::new(),
        &active.signal(),
        &active.config(),
    )
    .await?;
    Ok(Change::Handled)
}

struct Deps(Telegram, DraftRegistry);
impl Provides<Telegram> for Deps {
    fn provide(&self) -> &Telegram { &self.0 }
}
impl Provides<DraftRegistry> for Deps {
    fn provide(&self) -> &DraftRegistry { &self.1 }
}

let drafts = DraftRegistry::new();
let api = telegram(std::env::var("BOT_TOKEN")?)?;
let program = Bot::new(Deps(api, drafts.clone()))
    .plugin(Router::new().on(command("draft"), draft));
let actors = Registry::new(program, || ())
    .with_draft_registry(drafts)
    .start()?;
```

- Используйте `stream_rich_draft` для потоковой отправки структурированных блоков [`RichMessage`](/relega/ru/docs/replies/#structured-rich-messages).
- Для групповых чатов или серверов без поддержки эндпоинтов черновиков подключите `stream_draft_with_edit_fallback(...)`.
- Подробности о троттлинге, настройках курсора и переносе при переполнении смотрите в главе [Ответы, форматирование и стриминг](/relega/ru/docs/replies/#streaming-and-native-drafts).

## Структурированные rich-сообщения (`sendRichMessage`)

[`relega::telegram::rich::RichMessage`](https://github.com/bondiano/relega/blob/main/crates/core/src/rich.rs) собирает документы `InputRichMessage` из Bot API 10.x из типизированных блоков без ручной сборки вложенного JSON:

```rust
use relega::telegram::prelude::*;

async fn order(api: &Telegram, chat_id: i64) -> Result<(), BotError> {
    let doc = RichMessage::new()
        .heading("Order #42")
        .paragraph(text!["Status: ", bold("Confirmed")])
        .table(["Item", "Qty"], [["Espresso", "2"], ["Croissant", "1"]])
        .checklist([(true, "Paid"), (false, "Delivered")])
        .buttons([callback_button("Track", "order:track:42")?])
        .build();

    api.execute(SendRichMessage::new(chat_id, doc)).await?;
    Ok(())
}
```

Для вложения локальных файлов или буферов байтов через `attach://` внутри rich-блоков фото или документов используйте [`relega::telegram::client::rich::RichMessageUploads`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/rich.rs).

:::note
В Bot API 10.5 раскрывающиеся цитаты (`RichBlockExpandableBlockQuotation` и `InputRichBlockExpandableBlockQuotation`) заменяют поле `text` из версии 10.4 на `blocks: Vec<RichBlock>` / `Vec<InputRichBlock>`. Вызов `RichMessage::expandable_quote(body)` автоматически собирает структуру 10.5.
:::

## HTML-виджеты

HTML-виджеты из Bot API 10.4+ доступны через типизированные запросы и матчеры роутера:

- Отправляйте виджеты с помощью `SendWidget::new(chat_id, html)` (с `.allow_queries(true)` и `.is_shared(true)`) и `SendSharedWidget::new(...)`.
- Обновляйте данные виджетов методами `EditMessageWidgetData` и `EditSharedWidgetData`.
- Маршрутизируйте коллбеки виджетов через `widget_query` и `shared_widget_query` и отвечайте вызовом `AnswerWidgetQuery::new(query.id)`.
- Матчеры виджетов автоматически добавляют свои типы обновлений в статический вывод `allowed_updates`.

## `getMe` возвращает `BotFullInfo` и `setMySettings`

Два дополнения протокола Bot API 10.5 затрагивают запуск и настройку бота:

1. **`GetMe` возвращает `BotFullInfo` вместо `User`.**
   - Специфичные для ботов флаги (`can_join_groups`, `can_read_all_group_messages`, `supports_inline_queries`, `can_connect_to_business`, `has_main_web_app`, `has_topics_enabled`, `can_manage_bots` и др.) перенесены в `BotFullInfo` вместе с `has_topic_sidebar`, `active_usernames`, `inline_query_placeholder` и `needs_inline_query_location`.
   - `Polling` и `WebhookHandle::setup` автоматически помещают `BotFullInfo` в `TurnScope`, поэтому фильтрация `/cmd@other_bot` сверяет и `username`, и `active_usernames`.
2. **`SetMySettings`** задаёт глобальные настройки бота (например, `SetMySettings::new().has_topic_sidebar(true)`) и помечен идемпотентным в `method_info`.

## Эфемерные ответы только по callback и прочие поля 10.5

- Методы отправки с поддержкой эфемерных ответов на callback принимают `Option<ChatId>`, поэтому `SendMessage::for_callback(callback_query_id, text)` вызывается без отдельного `chat_id`.
- `WriteAccessAllowed` открывает поле `inviter: Option<User>`.
- Модели TON-кошельков и NFT, эндпоинты подарков (`GetUniqueGift`, `DeleteBusinessAccountGift`), темы оформления шаринга чатов (`GetChatShareThemeBackdrops`) и реакции Bot API 10.5 полностью сгенерированы в [`relega-telegram-types`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md).

## Обновление схемы и проверка

Запустите `cargo relega api-diff`, чтобы посмотреть структурный diff между архивным снимком 10.4 (`codegen/telegram/snapshots/10.4.json`) и текущим `codegen/telegram/api.json`. Полный процесс кодогенерации и заметки о совместимости описаны в [`codegen/README.md`](https://github.com/bondiano/relega/blob/main/codegen/README.md) и [`crates/telegram-client/PORTING.md`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/PORTING.md).
