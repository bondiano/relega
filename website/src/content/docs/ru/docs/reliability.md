---
title: "Масштабирование III: надёжность"
description: "Отказоустойчивые боты на Relega: изоляция ошибок и паник, супервизия и карантин акторов, границы подтверждения AckBoundary, разбор Unknown в outbox и корректная остановка."
sidebar:
  label: "Масштабирование III: надёжность"
---

При сетевом сбое результат платежа может остаться неизвестным, даже если актор уже сохранил состояние. Отделяйте ошибки обработчика от сбоев доставки, ограничивайте время остановки и сохраняйте данные для сверки операций после перезапуска.

## Многослойная изоляция ошибок и паник

Relega чётко разделяет штатные ошибки домена и API, неожиданные паники и зависшие фьючерсы:

1. **Типизированные ошибки обработчика (`Result<Change<S>, E>`):** возврат `Err(e)` прерывает ход и оставляет зафиксированное состояние `State<S>` **нетронутым**. Следующий апдейт по этому ключу увидит последнее консистентное состояние.
2. **Изоляция паник.** `PanicPolicy` применяется, когда паника при раскрутке стека достигает реестра. `CatchPanicLayer` может перехватить её раньше. В режиме `panic = "abort"` процесс завершается.
3. **Таймауты.** `Registry::turn_timeout` ограничивает время хода, а `TimeoutLayer` позволяет задать таймаут для отдельного обработчика. `slow_turn_threshold` только отправляет событие `RuntimeEvent::TurnSlow`.
4. **Бюджет перезапусков и карантин (`Registry::restart_budget`):** если битый апдейт или повреждённая сессия раз за разом вызывают панику, Relega отправляет в карантин **только этот ключ** после превышения `max_restarts` за окно `window` (по умолчанию 3 перезапуска за 60 секунд) и отвечает `RejectReason::RestartLimit`, не мешая остальным пользователям. Список ключей в карантине доступен через `actors.quarantined()`, а снятие карантина после исправления причины выполняется через `actors.admin_unquarantine(&key)`.

Оба примера используют `relega` со стандартными фичами и `tokio`, а также зависимость `tokio` с фичами `rt` и `macros`. Первый запускает реестр со стандартной политикой `PanicPolicy::KeepState` и проверяет остановку без сети.

```rust
use std::time::Duration;
use relega::bot::Bot;
use relega::runtime::{PanicPolicy, Registry};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let program = Bot::<(), (), _>::new(());
    let actors = Registry::new(program, || ())
        .turn_timeout(Duration::from_secs(30))
        .slow_turn_threshold(Duration::from_secs(5))
        .panic_policy(PanicPolicy::KeepState)
        .restart_budget(3, Duration::from_secs(60))
        .on_unfinished(|turn| eprintln!("{:?}", turn.reason))
        .start()?;
    assert!(actors.shutdown(Duration::from_secs(5)).await);
    Ok(())
}
```

## Выбор границы подтверждения (`AckBoundary`)

В поллинге `PollingAckMode` определяет, когда сдвигать смещение Telegram. В вебхуках `AckBoundary` определяет, когда возвращать HTTP 200.

- **Приём в память.** `PollingAckMode::InMemoryPipelined` и `AckBoundary::InMemory` для вебхуков могут подтверждать ходы, ожидающие в оперативной памяти. При сбое такие ходы можно потерять. По умолчанию поллинг использует `PollingAckMode::OnCompleteBarrier` и ждёт завершения батча.
- **Приём с записью на диск.** Передайте адаптер `DurableIngress` в `Polling::durable_ingress` или адаптер `WebhookIngress` в `AckBoundary::Logged`. До подтверждения приёма адаптер должен сохранить апдейт и квитанцию `(bot_id, update_id)` в транзакции `Tx1`.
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
3. `BlockedByUnknown` блокирует автоматическую повторную отправку этого эффекта и зависящих от него сообщений до сверки.
4. После подтверждения доставки используйте `ReconcileAction::ConfirmDelivered`, при подтверждённом отсутствии операции — `ReconcileAction::RequeuePending`, при окончательном отказе — `ReconcileAction::MarkFailed`. Для упавших ходов отдельно используйте `FailureLog` и `ManualReplayer`.

Полный протокол описан в главе [Сообщения, доставка и восстановление](/relega/ru/docs/messaging/).

## Координированная корректная остановка

`Polling` сам завершает работу реестра при выходе. Задайте `.shutdown_timeout(Duration::from_secs(20))` перед `.start()?`, затем вызовите `running.wait_until_shutdown().await?` для обработки `Ctrl+C` и `SIGTERM` на Unix. Если вы управляете реестром напрямую, дождитесь сигнала самостоятельно. Запустите пример и нажмите `Ctrl+C`, чтобы начать остановку.

```rust
use std::time::Duration;
use relega::bot::Bot;
use relega::runtime::{Registry, shutdown_signal};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let actors = Registry::new(Bot::<(), (), _>::new(()), || ()).start()?;
    shutdown_signal().await?;
    if !actors.shutdown(Duration::from_secs(20)).await {
        return Err("actor shutdown timed out".into());
    }
    Ok(())
}
```

Если используется планировщик, проверьте `unfinished_job_ids` в отчёте `scheduler.shutdown(Duration::from_secs(10)).await`. Вызовите `queue.shutdown()`, чтобы разбудить ждущие задачи исходящей очереди, затем освободите соединения с базой данных.

Задавайте таймаут супервизора (`TimeoutStopSec=35s` в `systemd`, `terminationGracePeriodSeconds: 35` в Kubernetes) строго больше суммы `actor_grace + scheduler_grace`, чтобы ОС не прислала `SIGKILL` посреди дренажа.

## Обновление схем без поломки активных пользователей

- **Версионирование сессий:** храните состояние через `VersionedSessionStore` и увеличивайте `SessionCodec::CURRENT_VERSION` при изменении полей. Нераспознанная или будущая версия возвращает `SessionError::Codec` и оставляет исходные байты на месте ради безопасного отката.
- **Версионирование флоу и диалогов:** `relega-flow` сохраняет `envelope_version`, `data_version` и стабильные wire-имена `#[step("wire_name")]`, а `dialog!` добавляет ревизию `@<rev>` в кнопки, чтобы клики по старым сообщениям не портили новый экран.

Готовые шаблоны `systemd`, `Dockerfile` и инструкции по бэкапу SQLite находятся в главах [Деплой и эксплуатация](/relega/ru/docs/operations/) и [Чеклист перед деплоем](/relega/ru/docs/deployment-checklist/).
