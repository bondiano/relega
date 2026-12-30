---
title: "Масштабирование II: высокие нагрузки"
description: "Масштабирование ботов Relega под высоким трафиком: FIFO-акторы по ключам, ограниченные очереди, early_filter, приоритеты, мультибот и горизонтальный кластер."
sidebar:
  label: "Масштабирование II: нагрузки"
---

Последовательная обработка апдейтов в одном цикле захлёбывается при первом же долгом запросе в базу, загрузке файла или стриминге LLM. С другой стороны, бездумный запуск отдельной задачи на каждый апдейт порождает гонки в сессиях и неконтролируемый рост памяти при всплесках трафика. Relega решает обе задачи через **шардированный ограниченный акторный рантайм** (`relega-tokio`).

## Параллелизм без гонок в сессиях

Каждый входящий апдейт получает ключ через `session_key` (по умолчанию `by_chat_and_sender`, доступны также `by_chat`, `by_user` или своя функция):

- **Между разными ключами:** апдейты выполняются параллельно на общем пуле воркеров Tokio.
- **Внутри одного ключа:** апдейты идут строго по одному в порядке FIFO-очереди актора.

Внешние мьютексы и middleware вроде `sequentialize` не требуются, а простаивающие акторы занимают **ноль** задач Tokio.

## Настройка лимитов `Registry` под нагрузку

Задавайте явные границы на `Registry`, чтобы пиковая нагрузка переходила в предсказуемый backpressure, а не в OOM:

```rust
use std::time::Duration;
use relega::runtime::{
    EarlyAction, OverflowPolicy, Priority, Registry, by_chat_and_sender,
};

let actors = Registry::new(program, Session::default)
    .session_key(by_chat_and_sender)
    .worker_pool_size(16)                         // число общих воркеров (по умолчанию (cpus*2).clamp(4, 64))
    .max_in_flight(512)                           // максимум незавершённых ходов глобально (по умолчанию 100)
    .max_actors(50_000)                           // максимум активных сессий в RAM (по умолчанию 10 000)
    .mailbox_capacity(32)                         // длина очереди на один ключ (по умолчанию 32)
    .idle_timeout(Some(Duration::from_secs(600))) // выгрузка неактивных сессий через 10 мин
    .overflow_policy(OverflowPolicy::Reject)      // явный возврат RejectReason::Full
    .priority(|update| {
        if update.pre_checkout_query.is_some() {
            Priority::High
        } else {
            Priority::Normal
        }
    })
    .start()?;
```

### Отсев лишнего трафика до создания актора (`early_filter`)

В нагруженных ботах (например, в крупных публичных группах) добавьте `.early_filter(...)`, чтобы отбрасывать заблокированные чаты, спам и ненужные события **до** создания актора, выделения очереди и обращения к хранилищу сессий:

```rust
let actors = Registry::new(program, Session::default)
    .early_filter(|update, deps, _scope| {
        if let Some(msg) = update.message.as_deref()
            && deps.blocklist.contains(msg.chat.id)
        {
            return EarlyAction::Stop;
        }
        EarlyAction::Continue
    })
    .start()?;
```

В ботах со стримингом LLM подключайте `.with_draft_registry(drafts)`: тогда апдейт `stopped_message_generation` мгновенно прервёт генерацию на входе, не дожидаясь окончания текущего хода актора.

## Long Polling и вебхуки под нагрузкой

| Параметр | Long Polling (`Polling`) | Вебхуки (`relega-axum`) |
| --- | --- | --- |
| **Пропускная способность** | Забирает батчи до 100 апдейтов за один `getUpdates` и раздаёт их по `Registry` | Telegram шлёт запросы параллельно (`max_connections` до 100, а на локальном Bot API Server до 100 000) |
| **Задержка** | Лишний RTT при простое; высокая скорость на постоянном потоке | Мгновенная push-доставка без холостых запросов |
| **Backpressure** | Замедляет продвижение `offset` и новые `getUpdates` при заполнении `max_in_flight` | Возвращает `503 Service Unavailable` при переполнении, чтобы Telegram повторил доставку позже |
| **Горизонтальное масштабирование** | Один активный poller на один токен бота | Несколько воркеров за балансировщиком поверх общей БД или кластерного роутинга |

### Автоматическое сужение `allowed_updates`

Telegram присылает все типы апдейтов, на которые вы подписаны. Relega вычисляет `allowed_updates` статически из собранного `Bot` через `Program::metadata()`, поэтому бот с командами и кнопками не тратит CPU на парсинг лишних `chat_member` или `message_reaction`.

### Как не блокировать приём исходящим вводом-выводом

- **Общий пул HTTP:** клонируйте один `Telegram` (`Client<ReqwestTransport>`) между обработчиками и соседними ботами (`api.transport().with_token(other_token)`), чтобы переиспользовать TCP/TLS-соединения.
- **Очередь отправки `RequestQueue`:** когда сотни акторов отвечают одновременно, подключайте [`RequestQueue`](/relega/ru/docs/flood-limits/), чтобы соблюдать лимит 30/с без лавины ошибок `429` и задержек `answerPreCheckoutQuery`.
- **Вынос тяжёлых вычислений:** перекодирование медиа, генерацию PDF и ML-инференс отправляйте в `tokio::task::spawn_blocking` или фоновые задачи [`Scheduler`](/relega/ru/docs/storage/), не удерживая слот актора.

## Запуск множества ботов в одном процессе

Поднимать отдельный рантайм для каждого из сотен ботов накладно по памяти и пулам соединений. Модуль [`relega_tokio::multibot`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/multibot.rs) размещает N ботов в одном общем `(BotId, K)` реестре с единым `max_in_flight`, динамическим `add_bot` / `remove_bot`, общим пулом `ReqwestTransport` через `with_token` и роутером `relega_axum::multi_bot_webhook_router` (`POST /webhook/{bot_id}`).

## Горизонтальное масштабирование на несколько узлов

Когда одного сервера перестаёт хватать, у Relega есть два штатных сценария (два несогласованных polling-цикла на один токен запускать нельзя):

1. **Несколько webhook-воркеров + PostgreSQL (`relega-postgres`):** N инстансов Axum работают с общим `PostgresDurableHost` / `PostgresKvStore`, транзакционным CAS и защитой владения `OwnerEpoch` (`VersionedSessionStore::claim_owner`).
2. **Реплицированный акторный кластер (`relega-cluster-net` + `relega-cluster-telegram`):** распределение ключей по узлам через HRW consistent hashing и репликация критичного состояния и inbox/outbox на кворум Paxos из 3 или 5 голосующих узлов с живой передачей владения. Подробнее см. [Распределённые кластеры](/relega/ru/docs/cluster/).

## Диагностика насыщения в реальном времени

Отслеживать горячие ключи и узкие места в продакшене можно через встроенную интроспекцию `Actors` или живой TUI [`relega-observer`](https://github.com/bondiano/relega/blob/main/crates/observer/README.md):

- `actors.summary()` показывает активных акторов, воркеры, текущие ходы и свободный запас.
- `actors.top_by_queue(10)` возвращает ключи с самыми глубокими очередями.
- `actors.stuck_turns(Duration::from_secs(10))` находит ходы, превысившие порог задержки.
- `actors.route_heatmap()` строит тепловую карту вызовов, ошибок и задержек по маршрутам.
