---
title: "Миграция с grammY на Relega"
description: "Перевод привычных паттернов grammY (Composer, Context flavors, session, conversations, трансформеры, runner и throttler) в типизированный Rust на Relega."
sidebar:
  label: "Миграция с grammY"
---

Это руководство сопоставляет типовые паттерны [`grammY`](https://grammy.dev/) на TypeScript (`Bot`, `Composer`, filter queries, `Context` flavors, `session`, `@grammyjs/conversations`, `bot.api.config.use`, `@grammyjs/runner`, `@grammyjs/auto-retry`, `@grammyjs/transformer-throttler`) с их идиоматичными аналогами в Relega на Rust.

## Соответствие базовых концепций

| `grammY` (TypeScript) | Relega (Rust) | Примечания |
| --- | --- | --- |
| `new Bot(process.env.BOT_TOKEN!)` | `relega::telegram::client_from_token(env::var("BOT_TOKEN")?)?` | Возвращает `Telegram` (`Client<ReqwestTransport>`). Для глобальных `parse_mode`, `protect_content` и других флагов подключите `ClientDefaults` |
| `bot.command("start", handler)` | `Router::new().on(command("start"), handler)` или `#[derive(BotCommands)]` | Маршрутизация в порядке объявления; `BotFullInfo` отфильтровывает `/start@other_bot` в группах и `.sync_commands()` включает синхронизацию через `setMyCommands` |
| `bot.on("message:text", handler)` | `.on(text, handler)` или `.on(text() & private(), handler)` | Типизированные матчеры покрывают все 29 видов апдейтов Bot API и комбинируются через `&`, `\|` и `!` |
| `new Composer()` + `bot.use(composer)` | `Router::new().scope("billing", billing_router)` / `.mount(...)` | Статическая композиция без накладных расходов на динамическую диспетчеризацию и с записью `RouteMatch` в трассировку |
| `Context` flavors (`MyContext`) | `Ctx` + `Res<T>` + `State<S>` + `Grant<T>` | Отсутствующая зависимость (`Provides<T>`) или забытая проверка `.authorize(...)` ловится на **этапе компиляции** |
| `session({ initial })` | Акторное состояние `State<S>` по ключу + `VersionedSessionStore` | Каждый `SessionKey` обрабатывается строго последовательно внутри своего актора, без гонок и ручного `sequentialize` |
| `@grammyjs/conversations` | `WaitHandle` / `#[derive(Scene)]` / `relega-flow` (`FlowEngine`) | На выбор: лёгкие ожидания и сцены в памяти или отказоустойчивый `FlowEngine` с версионированием в SQLite, PostgreSQL или Redis |
| `InlineKeyboard` / `@grammyjs/menu` | `InlineKeyboard` + `#[derive(CallbackData)]` / `dialog!` | Проверка лимита Telegram в 64 байта UTF-8 на этапе компиляции; живые односообщенческие экраны `dialog!` с защитой `@<rev>` |
| `bot.api.config.use(transformer)` | `api.with_transformer(transformer_fn(...))` или `impl Transformer` | Конвейер `A -> B -> transport -> B -> A` поверх `RawRequest` (см. [Трансформеры Bot API](/relega/ru/docs/transformers/)) |
| `@grammyjs/transformer-throttler` | `RequestQueue::new(QueueConfig::telegram())` | По умолчанию очередь пропускает до 30 запросов в секунду, до одного в секунду на личный чат и до 20 в минуту на группу. Приоритеты задаются через `QueueConfig::rules`. |
| `@grammyjs/auto-retry` | `api.with_retry(RetryPolicy::telega(), TokioSleeper)` | Соблюдает `429 retry_after` и проверяет `method_info::is_idempotent`, чтобы не повторять вслепую неидемпотентные POST-запросы |
| `@grammyjs/runner` + `sequentialize` | `Registry::new(program, default_state)` + `Polling` | Встроенный пул воркеров, ограниченные FIFO-очереди по ключам, backpressure и корректная остановка |
| `webhookCallback(bot, "express")` | `WebhookHandle::setup(...)` + `relega_axum::webhook_router` | Проверка секрета за постоянное время до чтения тела запроса, потоковый лимит `413`, `/healthz`, опциональный `WebhookIpFilter` |
| `bot.catch((err) => ...)` | `BotResult<S>` + `CatchPanicLayer` + `RestartBudget` | Ошибка в обработчике оставляет зафиксированную сессию нетронутой; паники изолированы по ключу актора |

## Сравнение обработчиков и middleware

### Было (`grammY`)

```ts
import { Bot, Context, session, InlineKeyboard } from "grammy";

interface SessionData {
  count: number;
}
type MyContext = Context & { session: SessionData };

const bot = new Bot<MyContext>(process.env.BOT_TOKEN!);
bot.use(session({ initial: (): SessionData => ({ count: 0 }) }));

bot.command("start", async (ctx) => {
  ctx.session.count += 1;
  const kb = new InlineKeyboard().text("Увеличить", "inc:1");
  await ctx.reply(`Визитов: ${ctx.session.count}`, { reply_markup: kb });
});

bot.callbackQuery(/^inc:(\d+)$/, async (ctx) => {
  const delta = Number(ctx.match[1]);
  ctx.session.count += delta;
  await ctx.answerCallbackQuery();
  await ctx.editMessageText(`Визитов: ${ctx.session.count}`);
});

bot.start();
```

### Стало (Relega)

Подключите `relega` с настройками по умолчанию и фичей `tokio`. Добавьте `tokio` с фичами `macros` и `rt-multi-thread`, затем задайте `BOT_TOKEN`.

```rust
use relega::telegram::prelude::*;

#[derive(Clone, Default)]
struct Session {
    count: u64,
}

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "inc")]
enum Action {
    Add(u64),
}

async fn on_start(_: Command, State(mut s): State<Session>, ctx: Ctx) -> BotResult<Session> {
    s.count += 1;
    let kb = InlineKeyboard::builder()
        .button(inline_callback_data("Увеличить", &Action::Add(1))?)
        .build()?;
    ctx.answer(format!("Визитов: {}", s.count)).keyboard(kb).await?;
    Ok(Change::Set(s))
}

async fn on_action(
    cb: Callback<Action>,
    State(mut s): State<Session>,
    ctx: Ctx,
) -> BotResult<Session> {
    let Action::Add(delta) = cb.data;
    s.count += delta;
    ctx.edit_text(format!("Визитов: {}", s.count)).await?;
    Ok(Change::Set(s))
}

#[tokio::main]
async fn main() -> Result<(), BotError> {
    let router = Router::new()
        .on(command("start"), on_start)
        .on(callback_data::<Action>(), on_action)
        .layer(auto_callback_answer());

    polling_from_env_with_session(router, Session::default)?.run().await
}
```

## Главные архитектурные отличия

1. **Отдельный `runner` и `sequentialize` не нужны:** в `grammY` базовый `bot.start()` обрабатывает апдейты последовательно, а при переходе на `@grammyjs/runner` приходится подключать `sequentialize()` ради защиты сессий от гонок. В Relega `Registry` из коробки обрабатывает разные ключи (`by_chat_and_sender` или `by_chat`) параллельно и гарантирует строгий FIFO-порядок внутри одного ключа.
2. **Явная фиксация состояния:** вместо мутации `ctx.session` на месте обработчик возвращает `Ok(Change::Handled)`, `Ok(Change::Set(next_state))` или `Ok(Change::Pass)`. Если сетевой вызов или запрос в БД упал посреди хода, зафиксированная сессия актора не портится.
3. **DI и права на этапе компиляции вместо рантаймовых `Context` flavors:** если в `grammY` забыть зарегистрировать middleware, которое добавляет поле в `ctx`, ошибка всплывёт только в рантайме. В Relega `Res<Db>` требует `Deps: Provides<Db>`, а `Grant<Admin>` требует `.authorize(...)` на внешнем роутере; оба условия проверяет `rustc`.
4. **Отказоустойчивые флоу вместо повторного проигрывания кода:** `@grammyjs/conversations` переигрывает тело функции с самого начала на каждый апдейт (поэтому побочные эффекты нужно оборачивать в `conversation.external(...)`). В Relega [`relega-flow`](/relega/ru/docs/flows/) сохраняет явные версионированные переходы шагов в SQLite, PostgreSQL или Redis и никогда не запускает прошлые побочные эффекты повторно.
5. **Продвинутые руководства в том же порядке:** если вы ориентируетесь на раздел Advanced из документации grammY, переходите к главам [Масштабирование I: большая кодовая база](/relega/ru/docs/structuring/), [Высокие нагрузки](/relega/ru/docs/scaling/), [Надёжность](/relega/ru/docs/reliability/), [Лимиты Telegram](/relega/ru/docs/flood-limits/), [Трансформеры Bot API](/relega/ru/docs/transformers/), [Telegram Business](/relega/ru/docs/telegram-business/), [Поддержка прокси](/relega/ru/docs/proxy/) и [Чеклист перед деплоем](/relega/ru/docs/deployment-checklist/).
