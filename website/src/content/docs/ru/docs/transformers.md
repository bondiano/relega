---
title: "Трансформеры Bot API"
description: "Перехват, логирование, изменение, кеширование, дозирование и подмена исходящих запросов Telegram Bot API через конвейер Transformer на Client<T>."
sidebar:
  label: "Трансформеры Bot API"
---

Каждый исходящий запрос через `Client<T>` (из `ctx.answer(...)`, `dialog!` или прямого `api.execute(SendMessage::new(...))`) проходит упорядоченную цепочку [`Transformer`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs) перед отправкой в HTTP-транспорт.

## Порядок выполнения

Трансформеры выполняются в **порядке регистрации** вокруг транспорта (`A -> B -> transport -> B -> A`):

```text
api.execute(req)
  │  сериализация и валидация
  ▼
Transformer A (до вызова)
  ▼
Transformer B (до вызова)
  ▼
RetryPolicy + Transport (HTTP POST)
  ▲
Transformer B (после вызова)
  ▲
Transformer A (после вызова)
  ▼
декодирование Request::Output
```

`RetryPolicy` работает на финальном шаге **внутри** стека трансформеров. Из этого следуют три практических свойства:
- `RequestQueue` запрашивает слот один раз, а все ретраи идут внутри полученного разрешения.
- `ClientDefaults` дополняет JSON-параметры один раз до всех попыток отправки.
- Трансформер логирования или метрик видит итоговый результат после завершения повторов.

## Встроенные трансформеры

В Relega входят пять готовых трансформеров для `Client<T>`:

| Трансформер | Удобный метод | Назначение |
| --- | --- | --- |
| `ClientDefaults` | `.with_defaults(ClientDefaults::new()...)` | Подставляет глобальные `parse_mode`, `link_preview_options`, `protect_content`, `disable_notification` и `allow_paid_broadcast`, не перезаписывая явно заданные поля запроса |
| `DefaultParseMode` | `.with_default_parse_mode(ParseMode::Html)` | Лёгкий трансформер только для `parse_mode` (пропускает запросы с уже заданным `parse_mode`, `entities` или `caption_entities`) |
| `GetMeCache` | `.with_get_me_cache(GetMeCache::new())` | Кеширует успешный ответ `getMe` и отдаёт сохранённый JSON без сетевого запроса (сброс через `.invalidate()`) |
| `CallbackAnswerTracker` | `.with_callback_answer_tracking()` | Фиксирует прямые вызовы `answerCallbackQuery`, чтобы `auto_callback_answer()` не отправлял повторный ответ |
| `RequestQueue` | `.with_transformer(queue)` | Соблюдает глобальные, початные, приоритетные лимиты и полосу `paid_broadcast` (см. [Лимиты Telegram](/relega/ru/docs/flood-limits/)) |

## Собственные трансформеры

### Замыкание через `transformer_fn`

Если собственное состояние не нужно, используйте `transformer_fn`. Функция получает [`RawRequest`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs) (`method`, `payload`, `target_chat_id`, `rule`, `paid_broadcast`) и `Next<'a>`:

Для примера с логированием нужен `tracing` 0.1, для модификации JSON нужен `serde_json` 1, а для очереди включите фичу `tokio` у `relega`. Задайте `BOT_TOKEN`. Каждый фрагмент настройки поместите в функцию, которая возвращает `Result<(), Box<dyn std::error::Error + Send + Sync>>`, и завершите её выражением `Ok(())`.

```rust
use std::time::Instant;
use relega::telegram::client::middleware::transformer_fn;

let api = relega::telegram::client_from_token(std::env::var("BOT_TOKEN")?)?.with_transformer(transformer_fn(
    |req, next| {
        Box::pin(async move {
            let method = req.method;
            let chat_id = req.target_chat_id;
            let started = Instant::now();

            let result = next.run(req).await;

            tracing::info!(
                method,
                ?chat_id,
                elapsed_ms = started.elapsed().as_millis(),
                ok = result.is_ok(),
                "вызов telegram bot api"
            );
            result
        })
    },
));
```

### Изменение исходящих JSON-параметров

Метод `req.modify_json(|val| ...)` позволяет прочитать и изменить сериализованный JSON-объект параметров. Он одинаково работает и для чистого JSON, и для multipart-загрузок (в `Payload::Multipart` параметры хранятся отдельно от бинарных частей):

```rust
use relega::telegram::client::middleware::transformer_fn;
use relega::telegram::client::ClientError;

let api = relega::telegram::client_from_token(std::env::var("BOT_TOKEN")?)?;
let api = api.with_transformer(transformer_fn(|mut req, next| {
    Box::pin(async move {
        if req.method == "sendMessage" {
            req.modify_json(|params| {
                if params.get("protect_content").is_none() {
                    params["protect_content"] = serde_json::json!(true);
                }
            })
            .map_err(|source| ClientError::Encode {
                method: req.method,
                source,
            })?;
        }
        next.run(req).await
    })
}));
```

### Короткое замыкание и отмена запросов

Трансформер не обязан вызывать `next.run(req)`:

- **Вернуть готовый ответ без сети:** верните `Ok(br#"{"ok":true,"result":true}"#.to_vec())` (удобно для кешей и dry-run режима).
- **Отменить вызов до выхода в сеть:** верните `Err(ClientError::Aborted { method: req.method, reason: "режим обслуживания".into() })`.

### Структура с реализацией `Transformer`

Когда трансформер хранит настройки или разделяемое состояние, реализуйте трейт `Transformer`:

Пример блокирует только методы с префиксами `send`, `delete` и `ban`. Другие операции записи, например `editMessageText`, пройдут через фильтр.

```rust
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use relega::telegram::client::middleware::{Next, RawRequest, TransformFuture, Transformer};
use relega::telegram::client::ClientError;

#[derive(Clone)]
pub struct ReadOnlyGuard {
    enabled: Arc<AtomicBool>,
}

impl Transformer for ReadOnlyGuard {
    fn transform<'a>(&'a self, req: RawRequest, next: Next<'a>) -> TransformFuture<'a> {
        Box::pin(async move {
            let is_write = req.method.starts_with("send")
                || req.method.starts_with("delete")
                || req.method.starts_with("ban");
            if is_write && self.enabled.load(Ordering::Relaxed) {
                return Err(ClientError::Aborted {
                    method: req.method,
                    reason: String::from("бот переведён в режим только чтения"),
                });
            }
            next.run(req).await
        })
    }
}
```

## Безопасность секретов (`OpaqueError`)

Внутри трансформера транспортные сбои приходят как `ClientError<OpaqueError>`. Реализации `Display` и `Debug` для `OpaqueError` намеренно скрывают исходную ошибку HTTP-клиента, поэтому логирование ошибок в пользовательском middleware не раскроет токен бота из URL.

## Композиция нескольких трансформеров

Подключайте слои от внешнего к внутреннему:

```rust
use relega::telegram::prelude::*;
use relega::telegram::client::{middleware::Transformer, retry::RetryPolicy};
use relega::runtime::{TokioSleeper, queue::RequestQueue};

fn configure(api: Telegram, audit_logger: impl Transformer + 'static, queue: RequestQueue) -> Telegram {
    api.with_defaults(ClientDefaults::new().parse_mode(ParseMode::Html))
        .with_get_me_cache(GetMeCache::new())
        .with_transformer(audit_logger)
        .with_transformer(queue)
        .with_retry(RetryPolicy::telega(), TokioSleeper)
}
```

Для настройки сетевого уровня (HTTP/SOCKS5-прокси, корневых сертификатов TLS или локального Bot API Server) переходите в главы [Поддержка прокси](/relega/ru/docs/proxy/) и [Клиент и транспорты](/relega/ru/docs/client/).
