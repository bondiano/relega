---
title: "Клиент и транспорты"
description: "relega-telegram-client служит независимым от транспорта клиентом Telegram Bot API 10.5 в Relega. Каждый сгенерированный метод оформлен как обычная Rust-структура, реализующая…"
---

[`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) служит независимым от транспорта клиентом Telegram Bot API 10.5 в Relega. Каждый сгенерированный метод оформлен как обычная Rust-структура, реализующая `Request`, с точным сетевым именем метода и декодируемым типом `Request::Output`. Клиент подходит и для полноценного бота на Relega, и отдельно в CLI, микросервисе или `#![no_std]`-прошивке.

![Конвейер клиента: ClientDefaults, трансформеры, приоритетные линии RequestQueue, транспорт и классификация ошибок](/relega/diagrams/d2/09-client-transport-retry.svg)

В асинхронном `Client<T>` можно подключить `ClientDefaults` для пропущенных параметров и `RequestQueue` для ограничения частоты запросов. Чтобы дать оплате приоритет, настройте отдельное правило и укажите его через `execute_with_rule`. Если явно не выбрать правило, запрос с `allow_paid_broadcast: true` использует отдельную полосу `paid_broadcast`.

## Вызов методов Bot API

Все 194 метода следуют единому соглашению: `::new(...)` принимает обязательные параметры в порядке спецификации, необязательные поля задаются сеттерами с теми же именами, а `api.execute(req)` сам выводит тип возвращаемого значения:

```rust
use relega::telegram::client::{Execute, model::Message, requests::SendMessage};

async fn greet<A: Execute<SendMessage>>(api: &A, chat_id: i64) -> Result<Message, A::Error> {
    api.execute(
        SendMessage::new(chat_id, "Hello!")
            .disable_notification(true)
            .protect_content(true),
    )
    .await
}
```

Поскольку трейт `Execute<R>` параметризован конкретным запросом, в модульных тестах достаточно замокать только `Execute<SendMessage>`, тогда как настоящий `Client<T>` реализует `Execute<R>` для всех 194 запросов.

## Выбор транспорта и режима исполнения

`relega-telegram-client` не тянет зависимостей от HTTP-клиентов и рантаймов. Выберите адаптер под вашу среду:

| Режим | Крейт / Фича | Вызов | Когда использовать |
| --- | --- | --- | --- |
| **Асинхронный Tokio (`reqwest`)** | `relega` (по умолчанию) или `relega-telegram-reqwest` | `relega::telegram::client_from_token(token)?` → `api.execute(req).await?` | Боты на long-polling, вебхуки Axum, асинхронные сервисы на Tokio |
| **Блокирующий синхронный (`ureq`)** | `relega` (`default-features = false, features = ["ureq"]`) или `relega-telegram-ureq` | `relega::telegram::sync_client(token)?` → `api.execute_sync(req)?` | CLI-утилиты, cron-скрипты, синхронные воркеры без зависимости от Tokio |
| **Локальный `!Send` async** | `relega-telegram-client` (`LocalTransport`) | `api.execute_local(req).await?` | Однопоточные исполнители, WASM или транспорты, хранящие `Rc` |
| **Собственный `#![no_std]`** | `relega-telegram-client` (`default-features = false`) | `Client::new(my_transport)` | Прошивки ESP32 или кастомные HTTP-стеки (см. [Встраиваемые системы и ESP32](/relega/ru/docs/esp32/)) |

### Синхронный клиент без Tokio

```rust
use relega::telegram::{client::requests::GetMe, sync_client};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api = sync_client(std::env::var("BOT_TOKEN")?)?;
    let me = api.execute_sync(GetMe::new())?;
    println!("Bot: {}", me.first_name);
    Ok(())
}
```

### Тестовый дата-центр Telegram и локальные серверы Bot API

И `ReqwestTransport`, и `UreqTransport` используют общий крейт [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) для валидации URL и токенов, таймаутов и ограничения размера ответа в 16 МиБ:

Для примера с логированием ниже также понадобится `tracing` 0.1. Задайте `BOT_TOKEN`. Каждый фрагмент настройки поместите в функцию, которая возвращает `Result<(), Box<dyn std::error::Error + Send + Sync>>`, и завершите её выражением `Ok(())`.

```rust
use relega::telegram::{ReqwestTransport, Telegram, TelegramEnvironment};

let transport = ReqwestTransport::builder(std::env::var("BOT_TOKEN")?)
    .environment(TelegramEnvironment::Test) // направляет запросы в /bot<token>/test/<method>
    .build()?;
let api = Telegram::new(transport);
```

Чтобы переключиться на собственный локальный сервер Telegram Bot API, вызовите `.base_url("http://127.0.0.1:8081")` на билдере транспорта.

## `ClientDefaults` и трансформеры запросов

### Глобальные значения по умолчанию

[`ClientDefaults`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs) добавляет общие параметры по умолчанию (`parse_mode`, `link_preview_options`, `protect_content`, `disable_notification`, `allow_paid_broadcast`) в каждый подходящий запрос, **не перезаписывая** поля, явно заданные на конкретном запросе:

```rust
use relega::telegram::prelude::*;

let api = telegram(std::env::var("BOT_TOKEN")?)?.with_defaults(
    ClientDefaults::new()
        .parse_mode(ParseMode::Html)
        .disable_notification(true),
);
```

### Трансформеры запросов (`Transformer`)

Оборачивайте любой `Client<T>` в middleware, которое инспектирует, логирует, изменяет или перехватывает исходящие `RawRequest` до отправки в транспорт (`A -> B -> transport -> B -> A`):

```rust
use relega::telegram::{Telegram, client::middleware::transformer_fn};

fn with_logging(api: Telegram) -> Telegram {
    api.with_transformer(transformer_fn(|req, next| {
        Box::pin(async move {
            let method = req.method;
            let res = next.run(req).await;
            tracing::debug!(method, ok = res.is_ok(), "telegram api call");
            res
        })
    }))
}
```

Для переписывания исходящих JSON-параметров вызывайте `req.modify_json(|val| { ... })`.

## Файлы, альбомы и ограниченные загрузки

- **Загрузка файлов (`InputFile`):** `InputFile::id(...)` и `InputFile::url(...)` уходят чистым JSON; `InputFile::bytes(...)`, `InputFile::path(...)`, `InputFile::reader(...)` и `InputFile::stream(...)` прикрепляют multipart-части с уникальными именами `attach://`.
- **Исходящие альбомы (`Album`):** проверяет число элементов (`2..=10`) и совместимость типов медиа ещё до чтения байтов:

```rust
use relega::telegram::prelude::*;
use relega::telegram::client::requests::SendMediaGroup;

async fn send_album(api: &Telegram, chat_id: i64) -> Result<(), BotError> {
    let album = Album::new()
        .photo(InputFile::id("cached-file-id"))
        .photo(InputFile::path("cover.jpg"))
        .build()?;
    api.execute(SendMediaGroup::new(chat_id, album)).await?;
    Ok(())
}
```

- **Скачивание файлов (`DownloadOptions`):** ограниченная чанковая загрузка (по умолчанию максимум 50 МиБ и чанки по 64 КиБ) с атомарным переименованием временного файла и его очисткой при ошибке или отмене (`download_bytes`, `download_to_file`, `download_stream` и варианты `*_sync` в `relega-telegram-ureq`).

## Классификация ошибок и безопасность повторных попыток

По умолчанию `Client::new(transport)` делает **одну попытку**. Каждый сбой разбирается через `ClientError`:

| Метод | Значение |
| --- | --- |
| `err.outcome()` | `Outcome::Transient`, `Outcome::Permanent` или `Outcome::Unknown` |
| `err.classify()` | Структурированный `ApiErrorKind` (`RateLimited`, `Unauthorized`, `Forbidden`, `BadRequest`, `Migrated` и др.) |
| `err.retry_after()` | `Duration`, извлечённый из поля `retry_after` при ответе Telegram HTTP `429` |
| `err.migrate_to_chat_id()` | Новый ID супергруппы после миграции обычной группы |
| `err.is_bot_blocked()` / `err.is_message_not_modified()` | Семантические предикаты, проверяющие HTTP-статус и описание Telegram вместе |

:::caution[Предупреждение]
**При обрыве соединения критична идемпотентность.** Если связь рвётся во время ожидания ответа на `getMe`, `method_info::is_idempotent("getMe")` возвращает `true`, и `RetryPolicy::telega()` безопасно повторяет запрос. Если же связь рвётся посреди `sendMessage`, результат равен `Outcome::Unknown`: Telegram мог уже доставить сообщение. Для критичных уведомлений и подтверждений оплаты используйте персистентный outbox (`SqliteDurableHost` / `PostgresDurableHost`) и явно сверяйте `Unknown` вместо слепого повтора POST-запросов. Подробности в главе [Сообщения, доставка и восстановление](/relega/ru/docs/messaging/#delivery).
:::

## Регулирование темпа, рассылки и мультибот

- **Приоритетная очередь `RequestQueue` (`relega-tokio`)** ограничивает частоту запросов по боту и по чатам. [Настройте правило](/relega/ru/docs/flood-limits/) для `answerPreCheckoutQuery`, чтобы запросы оплаты не ждали фоновых рассылок.
- **Рассылки с контрольными точками (`Broadcast` / `broadcast_text` / `broadcast_copy`):** поддерживают возобновление кампаний после сбоя через `.checkpoint(store, "campaign-id").checkpoint_every(n).run_checked().await` (с проверкой отпечатка списка получателей и эксклюзивной блокировкой; для `KvBroadcastCheckpointStore` включите фичу `storage` у `relega`).
- **Мультибот и управляемые боты (Managed Bots):** переиспользуйте один пул HTTP-соединений между несколькими токенами через `api.with_transport(api.transport().with_token(other_token)?)`, получайте токены управляемых ботов через [`relega::telegram::client::managed_bot::resolve_managed_bot_token`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/managed_bot.rs) и обслуживайте N ботов в одном общем реестре `(BotId, K)` с помощью `multi_bot_registry`, `ActiveBot<Telegram>`, `MultiBotPolling` и `MultiBotWebhook`.
