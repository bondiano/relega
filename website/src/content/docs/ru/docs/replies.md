---
title: "Ответы, форматирование и стриминг"
description: "Relega включает эргономичный экстрактор хода Ctx для повседневных ответов, вложенное форматирование без ручного экранирования через text![] / StyledText, документы RichMessage…"
---

Relega включает эргономичный экстрактор хода [`Ctx`](https://github.com/bondiano/relega/blob/main/src/telegram/ctx.rs) для повседневных ответов, вложенное форматирование без ручного экранирования через `text![]` / `StyledText`, документы `RichMessage` из Bot API 10.x, нативный стриминг черновиков для LLM, типизированные inline-клавиатуры и автоматический ответ на callback-запросы.

## Эргономичные ответы через `Ctx`

Извлеките `ctx: Ctx` (`Ctx<A = Telegram>`) в любом обработчике, чтобы получить ленивые билдеры запросов, реализующие `IntoFuture`, уже адресованные в текущий чат, ветку форума (`message_thread_id`) или бизнес-подключение:

```rust
use relega::telegram::prelude::*;

async fn on_start(_: Command, ctx: Ctx) -> BotResult {
    ctx.answer(text!["Welcome to ", bold("Relega"), "!"])
        .disable_notification(true)
        .await?;
    Ok(Change::Handled)
}
```

### Справочник шорткатов `Ctx`

| Метод | Действие |
| --- | --- |
| `ctx.answer(body)` | Отправить сообщение в текущий чат, ветку форума или бизнес-подключение |
| `ctx.reply(body)` | Отправить сообщение с цитированием входящего |
| `ctx.edit_text(body)` | Отредактировать исходное callback- или inline-сообщение на месте |
| `ctx.edit_markup(markup)` | Заменить или убрать (`None`) inline-клавиатуру |
| `ctx.answer_toast(text)` | Ответить на callback-запрос всплывающим тостом |
| `ctx.answer_alert(text)` | Ответить на callback-запрос модальным окном |
| `ctx.answer_callback()` | Молча убрать спиннер загрузки на кнопке |
| `ctx.answer_photo(file)` / `ctx.answer_document(file)` | Отправить медиа с необязательными `.caption(body)` и `.keyboard(...)` |
| `ctx.delete()` / `ctx.copy_here()` / `ctx.copy_to(chat)` | Удалить или скопировать входящее сообщение |
| `ctx.send_chat_action(action)` | Отправить одно действие чата (`Typing`, `UploadPhoto` и т. д.) |
| `ctx.execute(req)` | Выполнить любой сырой `Request` Bot API через клиент текущего хода |

Все текстовые методы принимают `OutgoingText`: обычный `&str` / `String`, [`StyledText`](https://github.com/bondiano/relega/blob/main/crates/core/src/format.rs) (`text![]`) или `RenderedText`. Перед `.await?` можно по цепочке добавить `.keyboard(...)`, `.parse_mode(...)`, `.disable_notification(true)`, `.protect_content(true)` или `.with_request(|req| ...)`.

## Форматирование без экранирования (`StyledText` и `text![]`)

Сырые строки HTML или MarkdownV2 ломаются в момент, когда пользовательский ввод содержит неэкранированный символ `_`, `*` или `<`. [`relega::telegram::format::StyledText`](https://github.com/bondiano/relega/blob/main/crates/core/src/format.rs) представляет форматирование в виде вложенного дерева и корректно рендерит его в Telegram HTML, `MarkdownV2` или позиционные массивы UTF-16 `MessageEntity`:

```rust
use relega::telegram::prelude::*;

async fn order(_: Command, ctx: Ctx) -> BotResult {
    let body = text![
        "Order ",
        code("#42"),
        " for ",
        bold(text!["Anya ", italic("(VIP)")]),
        "\n",
        blockquote("Deliver to the terrace table"),
    ];

    ctx.answer(body).await?;
    Ok(Change::Handled)
}
```

Доступные примитивы: `bold`, `italic`, `underline`, `strikethrough`, `spoiler`, `code`, `pre`, `link`, `blockquote`, `expandable_blockquote`, а также `date_time` (`<tg-time>`), `mention_user` (`text_mention`) и `custom_emoji`.

- **Парсинг внешней разметки:** преобразуйте готовые строки HTML или MarkdownV2 в `StyledText` с помощью `relega::telegram::format::html::parse` и `relega::telegram::format::markdown_v2::parse`.
- **Обратный экспорт входящих сообщений:** `MessageTextExt` превращает любое входящее `Message` из Telegram (текст + `entities`) обратно в `msg.to_styled_text()`, `msg.to_html()` или `msg.to_markdown_v2()`.
- **Разбиение сообщений без потерь:** `StyledText::split_utf16(4096)` делит длинные ответы по лимиту Telegram в 4096 кодовых единиц UTF-16, аккуратно переоткрывая активные стили в каждом фрагменте.

<a id="structured-rich-messages"></a>
## Структурированные rich-сообщения

Для карточек Bot API 10.x (`sendRichMessage` / `sendRichMessageDraft`) используйте [`relega::telegram::rich::RichMessage`](https://github.com/bondiano/relega/blob/main/crates/core/src/rich.rs):

```rust
use relega::telegram::prelude::*;

async fn send_card(ctx: Ctx) -> BotResult {
    let Some(chat_id) = ctx.chat_id().cloned() else {
        return Ok(Change::Pass);
    };
    let card = RichMessage::new()
        .heading("Release Checklist")
        .subheading("Bot API 10.5")
        .checklist([(true, "Typed models"), (true, "Draft streaming")])
        .quote_by("One actor owns each active key.", "Relega Architecture")
        .divider()
        .footer("Generated offline")
        .build();

    ctx.execute(SendRichMessage::new(chat_id, card)).await?;
    Ok(Change::Handled)
}
```

Для прикрепления бинарных файлов внутри rich-блоков фото или документов используйте [`relega::telegram::client::rich::RichMessageUploads`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/rich.rs).

<a id="streaming-and-native-drafts"></a>
## Стриминг и нативные черновики

![Нативный стриминг черновиков Bot API 10.5 и отмена до mailbox](/relega/diagrams/d2/10-draft-streaming.svg)

В [`relega::telegram::client::stream`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/stream.rs) доступны две стратегии стриминга:

1. **Нативный стриминг черновиков Bot API 10.5 (`stream_draft` / `stream_rich_draft`):**
   - Троттлит промежуточные обновления (по умолчанию раз в `250 ms`) и стримит напрямую через `sendMessageDraft` / `sendRichMessageDraft`.
   - Подключите [`DraftRegistry`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/draft.rs) через `Registry::with_draft_registry(drafts.clone())`, чтобы нажатие кнопки Stop в Telegram (`stopped_message_generation`) немедленно отменяло стрим ещё до почтового ящика актора.
   - Для чатов или серверов без поддержки черновиков включите `stream_draft_with_edit_fallback(...)`.
2. **Стриминг через редактирование (`stream_text` / `stream_into`):**
   - Отправляет начальное сообщение, троттлит промежуточные вызовы `editMessageText` (по умолчанию `700 ms`), добавляет живой курсор (`▌`) только на время вывода, пропускает временные ошибки 429/5xx в середине потока и аккуратно переходит на новое сообщение на границе 4096 кодовых единиц UTF-16.

## Inline-клавиатуры, `#[derive(CallbackData)]` и автоответ

Собирайте валидированные inline-клавиатуры через `InlineKeyboard::builder()` и типизированные данные `#[derive(CallbackData)]`:

```rust
use relega::telegram::prelude::*;

#[derive(CallbackData, Debug, Clone, PartialEq, Eq)]
#[callback(prefix = "page")]
struct PageCb {
    page: usize,
}

async fn page(_: Command, ctx: Ctx) -> BotResult {
    let kb = InlineKeyboard::builder()
        .callback_data("Prev", &PageCb { page: 1 })
        .callback_data("Next", &PageCb { page: 3 })
        .url("Docs", "https://github.com/bondiano/relega")
        .adjust([2, 1])
        .build()?;

    ctx.answer("Page 2").keyboard(kb).await?;
    Ok(Change::Handled)
}
```

- **Пагинация.** `.pagination(Pagination::new(items, per_page).page(current), |p| PageCb { page: p })` добавляет кнопки для перехода на предыдущую и следующую страницы, если они есть. Нумерация начинается с 1.
- **Никаких зависших спиннеров на кнопках:** подключите `.layer(auto_callback_answer())` на роутере (или `.auto_answer_callbacks()` на `PollingApp`). Любой обработанный callback-запрос, не вызвавший явно `answer_toast`, `answer_alert` или `AnswerCallbackQuery`, получает тихий ответ ровно один раз в конце хода и никогда дважды.

## Индикаторы набора и входящие альбомы

- **Повторяющиеся действия чата:** оборачивайте долгие обработчики в `handler.with_typing()` или `handler.with_chat_action(ChatAction::UploadPhoto)` (реэкспортированы в `relega::telegram::prelude::*`). Внутри [`ChatActionGuard`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/chat_action.rs) срабатывает сразу и повторяет отправку каждые 4 секунды (с сохранением форумных веток), пока обработчик не завершится или не будет отменён (`drop`).
- **Входящие медиагруппы (альбомы):** [`relega::telegram::album`](https://github.com/bondiano/relega/blob/main/crates/core/src/album.rs) собирает серии фото и видео с общим `media_group_id` по чатам с помощью дебаунса по скользящему окну, с изоляцией между чатами, сбросом при graceful shutdown и обходом активного ожидания. Матчите готовые альбомы напрямую через `.on(album, handle_album)` и извлекайте `incoming: IncomingAlbum`.
