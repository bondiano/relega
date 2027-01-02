---
title: "Миграция с `teloxide` на Relega"
description: "В этом руководстве собраны аналоги типовых паттернов teloxide в Relega и разобраны главные архитектурные отличия."
sidebar:
  label: "Миграция с teloxide"
---

В этом руководстве собраны аналоги типовых паттернов `teloxide` в Relega и разобраны главные архитектурные отличия.

## Соответствие базовых концепций

| `teloxide` | Relega | Примечания |
| --- | --- | --- |
| `Bot::from_env()` | `relega::telegram::client_from_token(env::var("BOT_TOKEN")?)?` | Возвращает `Telegram` (`Client<ReqwestTransport>`). Для глобальных `parse_mode`, `protect_content` и других опций используйте `ClientDefaults` |
| `dptree::entry().branch(...)` | `Router::new().on(...).on(...)` | Статическая маршрутизация с проверкой типов в порядке объявления; никаких паник `TypeMap` в рантайме для `Res<T>` и `State<S>` |
| `#[derive(BotCommands)]` | `#[derive(BotCommands)]` | Работает в паре с `.on(bot_commands::<Cmd>(), ok)` + `default_command_usage_layer()`, `.on_result(...)` и автоматической синхронизацией `setMyCommands` |
| `dptree::deps![...]` | `Bot::new(deps)` + `Provides<T>` + `Res<T>` / `Ctx` | Отсутствующие зависимости ловятся на **этапе компиляции**, а не в рантайме (`Provides<T> for T` встроен) |
| `Dialogue<S, Storage>` | `State<S>` + `#[derive(Scene)]` / `relega-flow` / `dialog!` | На выбор: `Scene` в памяти, отказоустойчивый `FlowEngine` или односообщенческий `dialog!` |
| `Dispatcher::builder(...).build().dispatch()` | `polling_from_env(router)?.run().await` (или `Registry` + `Polling`) | Ограниченные очереди акторов по ключам, супервизия, корректная остановка и backpressure |
| `webhooks::axum` | `WebhookHandle::setup(...)` + `relega_axum::webhook_router` | Проверка секрета за постоянное время до чтения тела запроса, потоковое ограничение `413` и опциональный `WebhookIpFilter` |
| `teloxide::utils::html` | `relega::telegram::format::{StyledText, text!, html, markdown_v2}` | Вложенное дерево форматирования (передаётся напрямую в `ctx.answer(text![...])`), парсеры HTML/MarkdownV2 и `MessageTextExt` |
| `Request::send().await` | `ctx.answer(...).await?` или `api.execute(SendMessage::new(...)).await` | Ленивые хелперы `IntoFuture` на `Ctx`, плюс 194 обычные структуры `Request` для прямого контроля над транспортом |
| `bot.throttle(...)` | `RequestQueue` (`Client::with_transformer`) | Приоритетные полосы, ограничение скорости на чат и автоматическая полоса `paid_broadcast` до 1000/с |

## Сравнение сигнатур обработчиков

### Было (`teloxide`)

```rust
async fn answer(bot: Bot, msg: Message, cmd: Command) -> ResponseResult<()> {
    match cmd {
        Command::Help => {
            bot.send_message(msg.chat.id, Command::descriptions().to_string()).await?;
        }
    }
    Ok(())
}
```

### Стало (Relega)

```rust
use relega::telegram::prelude::*;

#[derive(BotCommands)]
enum Cmd {
    /// Show help
    Help,
}

async fn answer(cmd: Cmd, ctx: Ctx) -> BotResult {
    match cmd {
        Cmd::Help => {
            ctx.answer("Available commands...").await?;
        }
    }
    Ok(Change::Handled)
}
```

## Главные отличия

1. **Явные переходы состояния:** обработчики возвращают `Ok(Change::Handled)`, `Ok(Change::Set(next_state))` или `Ok(Change::Pass)` вместо мутации хранилища диалога посреди выполнения. Если ход завершился с ошибкой, зафиксированное состояние остаётся нетронутым.
2. **DI и авторизация на этапе компиляции:** `Res<T>` требует `Deps: Provides<T>`, а `Grant<Admin>` требует `.authorize(...)` на внешнем роутере. Пропуск любого из условий вызывает ошибку компиляции.
3. **Оффлайн-тесты с детерминированным поведением:** замените самописные моки на `relega_testing::conversation()` и `stateful_telegram()`, чтобы проверять целые сценарии с командами, callback-кнопками и диалогами без сетевого ввода-вывода.
4. **Нативные возможности Bot API 10.5:** встроены `sendMessageDraft` / `sendRichMessageDraft` + `DraftRegistry` (`stopped_message_generation`), конструктор `RichMessage`, `#[derive(CallbackData)]` и запуск нескольких ботов внутри одного `Registry`.

## Исполняемый пример переноса (`teloxide` → Relega)

Полный пример миграции компилируется и проверяется в CI в [`tests/migration_teloxide.rs`](https://github.com/bondiano/relega/blob/main/tests/migration_teloxide.rs) (`cargo test -p relega --test migration_teloxide`).

### Шаги переноса одной команды и первой правки формы

1. **Замена `dptree::filter_command`:** сохраните enum `#[derive(BotCommands)]` и подключите его через `Router::new().on_typed_commands(handle_cmd)` — список команд для `setMyCommands` выводится из типа первого аргумента обработчика автоматически.
2. **Замена ручного разбора `callback_data`:** замените `format!("shop:inc:{id}:{rev}")` и `split(':')` на `#[derive(CallbackData)]`, `InlineKeyboard::builder().callback_data(...)` и `.on(callback_data::<OrderAction>(), handle_action)`.
3. **Замена `dialogue.update(...)`:** извлеките `State(mut form): State<OrderForm>` и возвращайте `Ok(Change::Set(form))` только после успешных ответов.
4. **Офлайн-проверка без токена:** прогоните `/order 42` и нажатие кнопки `+1 item` через `relega_testing::conversation()` и `stateful_telegram()`.
5. **Защита от устаревших кнопок:** повторное нажатие кнопки старой ревизии не изменяет количество в форме.

### Замеры переноса (внутренний контрольный прогон, база `0.4.0`)

| Показатель | База `teloxide` | Relega (`tests/migration_teloxide.rs`) |
| --- | --- | --- |
| Объём ручной связки маршрутов и callback | ~45 строк (`dptree` + `split(':')` + `Dialogue::update`) | **~14 строк** (`on_typed_commands` + `#[derive(CallbackData)]`) |
| Регистрация меню `setMyCommands` | Ручной вызов `Command::bot_commands()` | Автоматически из `Bot::metadata().commands` |
| Типовые ошибки переноса | Ловятся в рантайме (`TypeMap`, битый callback) | 2 ошибки пойманы на компиляции: отсутствующий `Provides<T>` и возврат `()` вместо `Result<Change<S>, E>` |
| Время до первой зелёной правки формы | Требует токен или свой HTTP-мок | **~8 мин** на перенос + **< 2 с** цикл правки `cargo test` |

> Примечание: замер отражает чистый внутренний контрольный перенос; независимые замеры внешних команд фиксируются в пилотном отчёте `0.5.0`.
