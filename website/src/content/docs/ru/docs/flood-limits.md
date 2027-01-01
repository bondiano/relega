---
title: "Масштабирование IV: лимиты Telegram"
description: "Защита от ошибок HTTP 429 с помощью RequestQueue, приоритетных полос, початного лимитирования, paid_broadcast 1000/с, идемпотентного RetryPolicy, возобновляемых рассылок Broadcast и RateLimitLayer."
sidebar:
  label: "Масштабирование IV: лимиты"
---

Telegram жёстко ограничивает частоту исходящих запросов и отвечает HTTP `429 Too Many Requests` (`parameters.retry_after`) при превышении квот. Если игнорировать ошибки `429`, длительность блокировок растёт. Relega сочетает **упреждающее ограничение скорости** (`RequestQueue`) и **реактивные повторы** (`RetryPolicy`) прямо в конвейере `Client<T>`.

## Лимиты Telegram Bot API

| Область | Ориентировочный лимит Telegram | Настройки по умолчанию (`QueueConfig::telegram()`) |
| --- | --- | --- |
| **Глобальный (все чаты)** | ~30 сообщений / сек | `overall_rate: Some(30)` за `1s` |
| **Один личный чат** | ~1 сообщение / сек | `PerChatLimits::private_rate = 1` за `1s` |
| **Одна группа, супергруппа или канал** | ~20 сообщений / мин | `PerChatLimits::group_rate = 20` за `60s` |
| **Платные рассылки (`allow_paid_broadcast: true`)** | До 1000 сообщений / сек | Автоматическая полоса `paid_broadcast` (`1000/с`) в обход порога 30/с |

## Упреждающее дозирование через `RequestQueue`

[`RequestQueue`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/queue.rs) реализует трейт `Transformer`: достаточно подключить его один раз на `Telegram`, чтобы защитить все вызовы `ctx.answer(...)` и `api.execute(...)`. Запросы `getUpdates` автоматически обходят очередь, поэтому приём новых апдейтов никогда не тормозит из-за рассылок.

Включите фичу `tokio` у `relega` в дополнение к стандартным фичам.

Задайте `BOT_TOKEN`. Каждый фрагмент настройки поместите в функцию, которая возвращает `Result<(), Box<dyn std::error::Error + Send + Sync>>`, и завершите её выражением `Ok(())`.

```rust
use std::time::Duration;
use relega::runtime::queue::{Pacing, PerChatLimits, QueueConfig, QueueRule, RequestQueue};
use relega::runtime::TokioSleeper;
use relega::telegram::client::retry::RetryPolicy;

let queue = RequestQueue::new(
    QueueConfig::telegram()
        .rule(QueueRule::new("checkout", 30, Duration::from_secs(1), 0))
        .rule(QueueRule::new("interactive", 25, Duration::from_secs(1), 2))
        .rule(QueueRule::new("bulk", 15, Duration::from_secs(1), 8))
        .per_chat(Some(PerChatLimits::telegram()))
        .pacing(Pacing::Smooth)
        .max_queue_size(Some(5_000)),
);

let api = relega::telegram::client_from_token(std::env::var("BOT_TOKEN")?)?
    .with_transformer(queue.clone())
    .with_retry(RetryPolicy::telega(), TokioSleeper);
```

### Приоритетные полосы и резерв пропускной способности

Меньшее число `priority` означает более высокий приоритет (`0` выше `2`, а `2` выше `8`). Когда настроено несколько уровней приоритета, `QueueConfig` автоматически резервирует `max(1, overall_rate / 5)` слотов для самого приоритетного уровня (настраивается через `.reserve(Some(n))`).

Указывайте полосу конкретного запроса через `Client::execute_with_rule` или `Request::with_rule`:

```rust
use relega::telegram::client::requests::{AnswerPreCheckoutQuery, SendMessage};
use relega::telegram::{Telegram, BotError};

async fn send(api: &Telegram, query_id: String, chat_id: i64) -> Result<(), BotError> {
    // Проходит в начало очереди (Telegram ждёт ответ максимум 10 секунд)
    api.execute_with_rule("checkout", AnswerPreCheckoutQuery::new(query_id, true))
        .await?;

    // Фоновое уведомление уступает живым ответам пользователям
    api.execute_with_rule("bulk", SendMessage::new(chat_id, "Еженедельный дайджест готов."))
        .await?;
    Ok(())
}
```

### Режимы `Burst` и `Smooth` и ограничение очереди

- **`Pacing::Burst` (по умолчанию):** пропускает запросы сразу по мере поступления в пределах окна, давая минимальную задержку в живых диалогах.
- **`Pacing::Smooth`:** равномерно распределяет выдачу разрешений (`window / rate`), сглаживая всплески при массовых рассылках и групповых уведомлениях.
- **Ограничение памяти:** задайте `.max_queue_size(Some(n))`, чтобы при перегрузке лишние запросы быстро возвращали `ClientError::QueueFull` вместо бесконечного роста памяти. Текущую нагрузку показывают `queue.len()`, `queue.in_flight()` и `queue.is_overheated()`.
- **Чистая остановка:** при завершении работы вызовите `queue.shutdown()`, чтобы ожидающие задачи сразу получили `ClientError::QueueClosed`.

## Обработка `429 Too Many Requests` через `RetryPolicy`

Даже при аккуратном дозировании временные всплески на стороне Telegram или несколько сервисов на одном токене могут вернуть `429`. Подключите `RetryPolicy::telega()` вместе с `TokioSleeper`:

- Повторы выполняются **внутри** уже полученного слота `RequestQueue`.
- При ответе `429` с `retry_after <= max_retry_after` (по умолчанию `60s`) клиент ждёт ровно указанное время и повторяет вызов.
- Если `retry_after` больше порога `max_retry_after`, клиент сразу возвращает `ClientError::Telegram`, чтобы вы могли отложить отправку в `Scheduler`, не удерживая актор.
- Для ручного разбора используйте методы `err.retry_after()`, `err.classify()`, `err.is_bot_blocked()` и `err.migrate_to_chat_id()`.

:::caution[Идемпотентность при повторах]
`RetryPolicy::telega()` повторяет `429` (Telegram явно отклонил запрос без выполнения), но для ошибок `5xx` и сетевых обрывов повторяет **только идемпотентные методы** (`RetryOn::OnlyIdempotent`). Не включайте `RetryOn::Always` вслепую для `sendMessage` или платежей, если дубликаты недопустимы.
:::

## Массовые и платные рассылки

Не делайте рассылку тысячам пользователей простым циклом `for chat_id in users { send_message().await }`: при перезапуске вы потеряете границу уже отправленных сообщений. Используйте [`relega_tokio::broadcast::Broadcast`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/broadcast.rs):

- Отправляет сообщения через ваш клиент `Telegram` с `RequestQueue`.
- `.checkpoint(store, "spring-release").checkpoint_every(50).run_checked().await` сохраняет прогресс в `KvBroadcastCheckpointStore`, проверяет отпечаток списка получателей и блокирует параллельный запуск. После сбоя рассылка возобновляется с последней сохранённой позиции. Сообщения, отправленные до записи очередной контрольной точки, могут прийти повторно.
- Для платных рассылок задайте `.allow_paid_broadcast(true)` на запросе или через `ClientDefaults` до очереди. Без явного правила `RequestQueue` выберет полосу `paid_broadcast` с лимитом 1000 запросов/с. Явное правило имеет приоритет.

## Защита от входящего флуда (`RateLimitLayer`)

Исходящая очередь защищает бота от лимитов Telegram, а входящий лимитер защищает самого бота от спамящего пользователя. Подключите `RateLimitLayer` к `Router` (или отдельному `.scope(...)`), чтобы ограничивать частоту входящих ходов по ключу до запуска обработчиков.
