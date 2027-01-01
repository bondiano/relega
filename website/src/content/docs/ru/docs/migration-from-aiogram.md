---
title: "Миграция с Python `aiogram` v3 на Relega"
description: "Это руководство переводит привычные концепции aiogram 3.x (Router, CallbackData, FSMContext, BaseMiddleware, DefaultBotProperties) на типизированные аналоги Relega в Rust."
sidebar:
  label: "Миграция с aiogram v3"
---

Это руководство переводит привычные концепции `aiogram` 3.x (`Router`, `CallbackData`, `FSMContext`, `BaseMiddleware`, `DefaultBotProperties`) на типизированные аналоги Relega в Rust.

## Соответствие концепций

| `aiogram` v3 | Relega | Примечания |
| --- | --- | --- |
| `Bot(token, default=DefaultBotProperties(...))` | `relega::telegram::client_from_token(token)?.with_defaults(ClientDefaults::new()...)` | Подставляет `parse_mode`, `link_preview_options`, `protect_content`, `disable_notification`, `allow_paid_broadcast` |
| `Router()` + `@router.message(Command("start"))` | `Router::new().on(command("start"), handler)` | Побеждает порядок объявления; `BotFullInfo` заполняется автоматически, поэтому `/start@other_bot` отфильтровывается сам |
| `class MyCb(CallbackData, prefix="item"): id: int` | `#[derive(CallbackData)] #[callback(prefix = "item")] struct MyCb { id: u64 }` | Проверяет изоляцию разделителя и лимит Telegram в 64 байта UTF-8; сопоставляется через `callback_data::<MyCb>()` |
| `F.chat_member` + `IS_MEMBER >> IS_ADMIN` | `chat_member_transition(ChatMemberTransitions::PROMOTED)` | Битовая маска (`JOIN \| LEAVE \| PROMOTED \| DEMOTED \| RESTRICTED \| BANNED \| UNBANNED`) |
| `StatesGroup` + `FSMContext` | `#[derive(Scene)]` + `impl_scene!` или `#[derive(DialogForm)]` / `dialog!` | Типизированные шаги; опциональное отказоустойчивое хранение через `relega-flow` + SQLite/Postgres/Redis |
| `BaseMiddleware` | Трейт `Middleware` + `Router::layer(...)` | Статическая диспетчеризация; встроенные `CallbackAnswerLayer`, `RateLimitLayer`, `ChatActionLayer`, `CatchPanicLayer`, `TimeoutLayer` |
| `CallbackAnswerMiddleware` | `auto_callback_answer()` (или `PollingApp::auto_answer_callbacks()`) | Гибридное отслеживание видит прямые вызовы `AnswerCallbackQuery` (автоматически отслеживаются на `Telegram`) и хелперы `ctx.answer_toast` / `TurnScope` |
| `Dispatcher` + `dp.start_polling(bot1, bot2)` | `multi_bot_registry(...)` + `MultiBotPolling` / `MultiBotWebhook` | Общие лимиты, изоляция сессий по `(BotId, K)`, динамические `add_bot`/`remove_bot`, экстрактор `ActiveBot<Telegram>` |
| `aiogram.utils.formatting` (`Bold(Italic(...))`) | `relega::telegram::text![bold(italic("..."))]` / `StyledText` | Плюс `html::parse`, `markdown_v2::parse` и `msg.to_html()` / `msg.to_markdown_v2()` |
| `aiogram.webhook.aiohttp_server` | `relega_axum::webhook_router_with_config(...)` | Проверка секрета за постоянное время до чтения тела запроса + опциональный `WebhookIpFilter` для CIDR Telegram |
| `aiogram.utils.i18n` / Fluent | `relega-i18n` (макрос `t!` + опциональная фича `fluent`) | Проверка ключей и плейсхолдеров на этапе компиляции и опциональная CLDR-плюрализация `.ftl` |

## Сравнение `CallbackData`

### Было (`aiogram` v3)

```python
class OrderCb(CallbackData, prefix="ord"):
    action: str
    order_id: int

@router.callback_query(OrderCb.filter(F.action == "cancel"))
async def cancel_order(query: CallbackQuery, callback_data: OrderCb):
    await query.message.edit_text(f"Cancelled #{callback_data.order_id}")
    await query.answer()
```

### Стало (Relega)

```rust
use relega::telegram::prelude::*;

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "ord")]
enum OrderCb {
    Cancel(u64),
}

let router = Router::<(), BotError, Telegram>::new()
    .on(callback_data::<OrderCb>(), |cb: Callback<OrderCb>, ctx: Ctx| async move {
        let OrderCb::Cancel(order_id) = cb.data;
        ctx.edit_text(format!("Cancelled #{order_id}")).await?;
        Ok(Change::Handled)
    })
    .layer(auto_callback_answer());
```

## Модель конкурентности

В `aiogram` обработчики для одного чата могут чередоваться конкурентно, пока вы сами не добавите блокировки по чату. В Relega каждым ключом `SessionKey` (`by_chat_and_sender` по умолчанию или `by_chat`) владеет один актор, который обрабатывает по одному ходу за раз. Это убирает гонки за состояние сессии, пока разные чаты работают параллельно. Для длинных потоков черновиков от LLM, где пользователь может нажать «Стоп» посреди хода, `Registry::with_draft_registry(drafts)` перехватывает `stopped_message_generation` до почтового ящика актора, и отмена срабатывает сразу.
