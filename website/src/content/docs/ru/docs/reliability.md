---
title: "Масштабирование III: надёжность"
description: "Отказоустойчивые боты на Relega: изоляция ошибок и паник, супервизия и карантин акторов, границы подтверждения AckBoundary, разбор Unknown в outbox и корректная остановка."
sidebar:
  label: "Масштабирование III: надёжность"
---

В продакшене сбои неизбежны: Telegram рвёт соединение посреди запроса, база тормозит, внешний сервис паникует, а оркестратор шлёт `SIGTERM` при выкатке. Надёжность строится на трёх гарантиях: один битый апдейт не роняет весь процесс, активные ходы успевают завершиться при остановке, а состояние в базе не расходится с внешними побочными эффектами.

## Многослойная изоляция ошибок и паник

Relega чётко разделяет штатные ошибки домена и API, неожиданные паники и зависшие фьючерсы:

1. **Типизированные ошибки обработчика (`Result<Change<S>, E>`):** возврат `Err(e)` прерывает ход и оставляет зафиксированное состояние `State<S>` **нетронутым**. Следующий апдейт по этому ключу увидит последнее консистентное состояние.
2. **Изоляция паник (`PanicPolicy` + `CatchPanicLayer`):** паника внутри хода перехватывается супервизором и не убивает воркер и чужих акторов.
3. **Таймауты (`Registry::turn_timeout`, `slow_turn_threshold`, `TimeoutLayer`):** ограничивают длительность хода, чтобы зависший внешний API не заблокировал очередь пользователя навсегда.
4. **Бюджет перезапусков и карантин (`Registry::restart_budget`):** если битый апдейт или повреждённая сессия раз за разом вызывают панику, Relega отправляет в карантин **только этот ключ** после превышения `max_restarts` за окно `window` (по умолчанию 3 перезапуска за 60 секунд) и отвечает `RejectReason::RestartLimit`, не мешая остальным пользователям. Список ключей в карантине доступен через `actors.quarantined()`, а снятие карантина после исправления причины выполняется через `actors.admin_unquarantine(&key)`.

```rust
use std::time::Duration;
use relega::runtime::{PanicPolicy, Registry};

let actors = Registry::new(program, Session::default)
    .turn_timeout(Duration::from_secs(30))
    .slow_turn_threshold(Duration::from_secs(5))
    .panic_policy(PanicPolicy::Restart)
    .restart_budget(3, Duration::from_secs(60))
    .on_unfinished(|unfinished| {
        tracing::warn!(reason = ?unfinished.reason, "незавершённый ход при остановке");
    })
    .start()?;
```

## Выбор границы подтверждения (`AckBoundary`)

Главная причина тихой потери апдейтов в бот-фреймворках: бот подтверждает получение апдейта Telegram раньше, чем надёжно сохраняет его. В Relega граница подтверждения (`AckBoundary`) задаётся явно:

- **In-memory polling / `AckBoundary::InMemory`:** быстрый режим для stateless-ботов или задач с best-effort доставкой. При жёстком падении (`SIGKILL`) ходы из очередей в RAM теряются.
- **Durable polling (`Polling::durable_ingress`) / `AckBoundary::Logged`:** работает поверх `SqliteDurableHost` или `PostgresDurableHost`. Смещение `getUpdates` двигается (или вебхук отдаёт `200 OK`) **только после коммита `Tx1`**, фиксирующего апдейт и квитанцию дедупликации `(bot_id, update_id)` на диске. При ошибке записи на диск или во время остановки вебхук отдаёт `503 Service Unavailable`, и Telegram повторяет доставку.
- **Кворумный приём в кластере (`relega-cluster-telegram`):** подтверждает апдейты только после записи на кворум Paxos.

:::caution[Встроенные ответы вебхука против сохранности]
Режим `AckBoundary::InMemory { allow_webhook_reply: true }` позволяет отвечать прямо в HTTP-теле вебхука, но не гарантирует сохранность при падении. Для платежей, заказов и тикетов поддержки используйте `AckBoundary::Logged` или durable polling.
:::

## Неидемпотентные эффекты и `Outcome::Unknown`

Обрыв сети во время исходящего вызова Bot API делится на два принципиально разных случая:

- **Идемпотентные чтения (`getMe`, `getChat`, `getFile`):** `method_info::is_idempotent` возвращает `true`, и `RetryPolicy::telega()` безопасно повторяет запрос.
- **Неидемпотентные записи (`sendMessage`, `refundStarPayment`, `sendInvoice`):** если TCP-соединение оборвалось после отправки запроса, но до получения ответа, исход получает статус `Outcome::Unknown` (Telegram мог уже выполнить действие).

В двутранзакционном `DurableHost` (`SqliteDurableHost` или `PostgresDurableHost`):

1. Изменение доменного состояния и намерение внешнего эффекта фиксируются атомарно в outbox.
2. При неоднозначном сетевом обрыве запись в outbox получает статус `EffectStatus::Unknown`.
3. После перезапуска Relega **никогда** не отправляет `Unknown`-эффект повторно в автоматическом режиме (`BlockedByUnknown`), исключая дубли сообщений и двойные возвраты.
4. Оператор проверяет фактическое состояние во внешней системе и явно закрывает запись (`ReconcileAction::MarkDelivered` или `ReconcileAction::Retry`), а упавшие ходы воспроизводит через `FailureLog` + `ManualReplayer`.

Полный протокол описан в главе [Сообщения, доставка и восстановление](/relega/ru/docs/messaging/).

## Координированная корректная остановка

При деплое нельзя резко обрывать процесс. Подключите `relega::telegram::prelude::shutdown_signal()` (`Ctrl+C` и `SIGTERM` на Unix) к четырёхшаговой последовательности остановки:

```rust
use std::time::Duration;
use relega::telegram::prelude::*;

shutdown_signal().await?;

// 1. Остановить приём новых апдейтов (в вебхуке перевести /healthz в 503)
running.stop();

// 2. Дождаться завершения принятых ходов за отведённое grace-окно
let report = actors.shutdown(Duration::from_secs(20)).await;
tracing::info!(?report, "акторы остановлены");

// 3. Остановить фоновые задачи и разбудить ожидающих в исходящей очереди
let jobs = scheduler.shutdown(Duration::from_secs(10)).await;
queue.shutdown();

// 4. Корректно закрыть пулы БД / соединения SQLite до выхода
drop(jobs);
```

Задавайте таймаут супервизора (`TimeoutStopSec=35s` в `systemd`, `terminationGracePeriodSeconds: 35` в Kubernetes) строго больше суммы `actor_grace + scheduler_grace`, чтобы ОС не прислала `SIGKILL` посреди дренажа.

## Обновление схем без поломки активных пользователей

- **Версионирование сессий:** храните состояние через `VersionedSessionStore` и увеличивайте `SessionCodec::CURRENT_VERSION` при изменении полей. Нераспознанная или будущая версия возвращает `SessionError::Codec` и оставляет исходные байты на месте ради безопасного отката.
- **Версионирование флоу и диалогов:** `relega-flow` сохраняет `envelope_version`, `data_version` и стабильные wire-имена `#[step("wire_name")]`, а `dialog!` добавляет ревизию `@<rev>` в кнопки, чтобы клики по старым сообщениям не портили новый экран.

Готовые шаблоны `systemd`, `Dockerfile` и инструкции по бэкапу SQLite находятся в главах [Деплой и эксплуатация](/relega/ru/docs/operations/) и [Чеклист перед деплоем](/relega/ru/docs/deployment-checklist/).
