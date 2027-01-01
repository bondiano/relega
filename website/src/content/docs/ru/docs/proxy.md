---
title: "Поддержка прокси"
description: "Маршрутизация трафика Telegram в Relega через HTTP, HTTPS и SOCKS5-прокси, настройка корпоративных корневых сертификатов TLS и работа с локальным Bot API Server."
sidebar:
  label: "Поддержка прокси"
---

При деплое за корпоративным файрволом, исходящим шлюзом или в сетях с ограниченным доступом к `api.telegram.org` настройте прокси или кастомный адрес прямо в [`ReqwestTransport::builder`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/src/builder.rs).

## HTTP и HTTPS-прокси (`ReqwestTransport`)

Метод `ReqwestTransport::builder(token).build_with(http)` принимает настроенный `reqwest::ClientBuilder`, сохраняя все защитные инварианты Relega: отключённые редиректы, отключённый `Referer`, запрет подробного wire-логирования (чтобы токен не утёк в логи) и `retry::never()`, оставляя повторы за `RetryPolicy`:

Зависимости перечислены ниже в разделе SOCKS5. В примере с HTTP также задайте `PROXY_PASSWORD`. Задайте `BOT_TOKEN`. Каждый фрагмент настройки поместите в функцию, которая возвращает `Result<(), Box<dyn std::error::Error + Send + Sync>>`, и завершите её выражением `Ok(())`.

```rust
use std::time::Duration;
use relega::telegram::{ReqwestTransport, Telegram};

let proxy = reqwest::Proxy::all("http://proxy.internal:8080")?
    .basic_auth("bot-egress", &std::env::var("PROXY_PASSWORD")?);

let http = reqwest::Client::builder()
    .tls_backend_native()
    .proxy(proxy);

let transport = ReqwestTransport::builder(std::env::var("BOT_TOKEN")?)
    .connect_timeout(Duration::from_secs(10))
    .timeout(Duration::from_secs(45)) // должен быть больше poll timeout + 5s
    .build_with(http)?;

let api = Telegram::new(transport);
```

Клонирование `api` и создание клиентов для других токенов через `api.transport().with_token(other_token)?` переиспользуют один и тот же пул соединений через прокси.

## Прокси SOCKS5

`reqwest` поддерживает `socks5://` и `socks5h://` (разрешение DNS на стороне прокси), если включить фичу `socks` в `Cargo.toml` вашего приложения:

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git" }
reqwest = { version = "0.13", default-features = false, features = ["native-tls", "socks"] }
```

Затем передайте `reqwest::Proxy::all("socks5h://127.0.0.1:1080")` в `build_with`:

```rust
use relega::telegram::{ReqwestTransport, Telegram};

let token = std::env::var("BOT_TOKEN")?;
let proxy = reqwest::Proxy::all("socks5h://127.0.0.1:1080")?;
let transport = ReqwestTransport::builder(token)
    .build_with(reqwest::Client::builder().tls_backend_native().proxy(proxy))?;
let api = Telegram::new(transport);
```

Используйте `socks5h://` вместо `socks5://`, если локальный DNS заблокирован: тогда имя `api.telegram.org` разрешает сам прокси-сервер.

## Игнорирование системных переменных прокси

По умолчанию `reqwest::Client::builder()` учитывает переменные окружения `HTTPS_PROXY` и `ALL_PROXY`. Чтобы явно отключить прокси (например, при подключении к локальному сайдкару или тестовому стенду на loopback), вызовите `.no_proxy()`:

```rust
use relega::telegram::ReqwestTransport;

let token = std::env::var("BOT_TOKEN")?;
let transport = ReqwestTransport::builder(token)
    .build_with(reqwest::Client::builder().tls_backend_native().no_proxy())?;
```

## Свой корневой сертификат TLS и локальный Bot API Server

### Корпоративная TLS-инспекция / частный CA

Если исходящий прокси переподписывает TLS частным корневым сертификатом, добавьте его в `reqwest::ClientBuilder`:

```rust
use relega::telegram::ReqwestTransport;

let token = std::env::var("BOT_TOKEN")?;
let pem = std::fs::read("/etc/ssl/certs/corp-root.pem")?;
let cert = reqwest::Certificate::from_pem(&pem)?;

let transport = ReqwestTransport::builder(token)
    .build_with(
        reqwest::Client::builder()
            .tls_backend_native()
            .tls_certs_merge([cert])
            .proxy(reqwest::Proxy::all("http://proxy.internal:8080")?),
    )?;
```

### Локальный Telegram Bot API Server

Вместо проксирования можно поднять официальный локальный Telegram Bot API Server (он снимает лимиты 20 МБ на скачивание и 50 МБ на загрузку и позволяет отдавать файлы по локальному пути) и указать его адрес:

```rust
use relega::telegram::{ReqwestTransport, Telegram};

let token = std::env::var("BOT_TOKEN")?;
let transport = ReqwestTransport::builder(token)
    .base_url("http://127.0.0.1:8081")
    .build()?;
let api = Telegram::new(transport);
```

`relega-telegram-http` строго валидирует адреса: **обычный `http://` разрешён только на loopback** (`127.0.0.1`, `localhost`, `[::1]`). Любой внешний `base_url` обязан использовать `https://` и не содержать логин/пароль, query-параметры или фрагменты.

## Таймауты и long polling через прокси

- **Запас на опрос:** `ReqwestTransport` требует дедлайн не меньше `max(30s, poll_timeout + 5s)`. Задавая `.timeout(...)` вручную, оставляйте минимум 5 секунд сверх таймаута `getUpdates` (например, `timeout(Duration::from_secs(40))` для 30-секундного опроса), иначе `getUpdates` сразу завершится с `TransportError::PollTimeout`.
- **Таймаут простоя на прокси:** если корпоративный прокси рвёт «молчащие» TCP-соединения через 60 секунд, уменьшите таймаут `getUpdates` (например, до `25s`), чтобы каждый запрос завершался с запасом.

## Синхронный транспорт `UreqTransport`

[`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) намеренно отключает автоопределение прокси (`.proxy(None)`) и редиректы ради предсказуемой работы CLI. Для прокси в асинхронном боте используйте `ReqwestTransport::builder(token).build_with(...)`, а для нестандартного синхронного стека реализуйте трейт [`relega_telegram_client::SyncTransport`](/relega/ru/docs/client/) напрямую.
