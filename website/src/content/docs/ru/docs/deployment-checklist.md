---
title: "Чеклист перед деплоем"
description: "Предрелизная проверка продакшен-бота на Relega: безопасность приёма, лимиты Telegram, надёжное хранение, корректная остановка, секреты и наблюдаемость."
sidebar:
  label: "Чеклист перед деплоем"
---

Пройдите этот список перед запуском бота Relega в продакшен. Готовые юниты `systemd`, `Dockerfile` и команды восстановления приведены в главе [Деплой и эксплуатация](/relega/ru/docs/operations/).

## 1. Приём апдейтов и транспорт

- [ ] **Выберите один способ приёма на токен.** `Polling::new` вызывает `deleteWebhook` при старте. `Polling::from_updates` ожидает уже подготовленный адрес. До запуска поллинга остановите обработчики вебхуков.
- [ ] **Минимальный `allowed_updates`:** используйте автоматический статический вывод из `Program::metadata()`, не подписываясь на неиспользуемые события.
- [ ] **Проверка секрета вебхука за постоянное время:** задайте стойкий `WebhookConfig::secret_token(...)` и передайте его же в `setWebhook`.
- [ ] **Лимит тела запроса:** оставьте ограниченным `WebhookConfig::max_body_bytes(...)`, чтобы слишком большие запросы отбрасывались с `413 Payload Too Large` прямо при чтении потока.
- [ ] **Фильтрация IP Telegram (при необходимости):** включите `WebhookIpFilter::TelegramDirect` или `WebhookIpFilter::TelegramTrustedProxy(...)` в `relega-axum` (не доверяйте сырому `X-Forwarded-For` без явного экстрактора доверенного прокси).
- [ ] **Завершайте TLS на внешнем прокси.** Используйте TLS 1.2/1.3 для HTTPS и ограничьте доступ к `/healthz` оркестратором.
- [ ] **Запас таймаутов с прокси:** убедитесь, что `timeout >= poll_timeout + 5s` (см. [Поддержка прокси](/relega/ru/docs/proxy/)).

## 2. Лимиты Telegram и повторы

- [ ] **Подключите `RequestQueue`.** Вызовите `.with_transformer(RequestQueue::new(QueueConfig::telegram()))` у клиента для применения стандартных глобальных лимитов и лимитов по чатам (см. [Лимиты](/relega/ru/docs/flood-limits/)).
- [ ] **Приоритеты для критичных вызовов:** вынесите `answerPreCheckoutQuery` (жёсткий дедлайн 10 секунд) и живые ответы в более приоритетные `QueueRule`, чем массовые уведомления.
- [ ] **Идемпотентные повторы:** подключите `.with_retry(RetryPolicy::telega(), TokioSleeper)` для автоматического ожидания `retry_after` при ответе `429`. При `5xx` и разрыве соединения повторяются только идемпотентные запросы.
- [ ] **Ограничение спамящих пользователей:** добавьте `RateLimitLayer` на пользовательские маршруты и `early_filter` на `Registry` для отсева мусора до создания акторов.
- [ ] **Рассылки с контрольными точками:** отправляйте массовые уведомления через `Broadcast::new(...).checkpoint(...)`, а не простым циклом.

## 3. Хранение состояния, надёжность и обновления

- [ ] **Осознанный выбор `AckBoundary`:** используйте `Polling::durable_ingress` или `AckBoundary::Logged` (SQLite WAL или PostgreSQL) везде, где потеря апдейта при падении недопустима.
- [ ] **SQLite только на локальном POSIX-диске:** не размещайте `.sqlite3` на NFS/SMB; настройте онлайн-бэкапы (`sqlite3 bot.db ".backup ..."`).
- [ ] **Версионирование схем:** используйте `VersionedSessionStore` с явным `SessionCodec::CURRENT_VERSION` и стабильные wire-имена `#[step("wire_name")]` в `relega-flow` ради безопасных выкаток и откатов.
- [ ] **Подготовьте порядок восстановления.** Перед запуском `ManualReplayer` просмотрите записи через `failure_log.list_all(page_size).await?`. Отдельно сверьте `EffectStatus::Unknown` и выберите `ReconcileAction::ConfirmDelivered`, `ReconcileAction::RequeuePending` или `ReconcileAction::MarkFailed` (см. [Надёжность](/relega/ru/docs/reliability/)).
- [ ] **Защита от двух независимых писателей:** не подключайте два процесса на запись к одному файлу SQLite и не делите токен без `OwnerEpoch` fencing (`PostgresDurableHost` или `relega-cluster-net`).

## 4. Параллелизм, супервизия и остановка

- [ ] **Явные лимиты `Registry`:** настройте `max_in_flight`, `max_actors`, `mailbox_capacity`, `idle_timeout` и `turn_timeout` под доступную память и SLO задержек (см. [Высокие нагрузки](/relega/ru/docs/scaling/)).
- [ ] **Изолируйте паники.** Выберите `PanicPolicy::KeepState`, `PanicPolicy::ReloadFromLoader` или `PanicPolicy::QuarantineImmediately`. Задайте `restart_budget(max_restarts, window)` и подключите `on_unfinished(...)` для ходов, не завершившихся к сроку остановки.
- [ ] **Согласуйте остановку.** `running.wait_until_shutdown().await?` останавливает поллинг и его реестр. Для самостоятельного реестра остановите приём и проверьте `actors.shutdown(grace).await`. Затем проверьте `scheduler.shutdown(grace).await`, вызовите `queue.shutdown()` и закройте соединения с БД.
- [ ] **Таймаут супервизора с запасом:** задайте `TimeoutStopSec` или `terminationGracePeriodSeconds` строго больше суммы `actor_grace + scheduler_grace`.

## 5. Безопасность и секреты

- [ ] **Секреты вне Git и логов:** передавайте `BOT_TOKEN`, секрет вебхука, URI БД и пароли прокси через переменные окружения или менеджер секретов (Relega скрывает токены в `TransportError` и `OpaqueError`).
- [ ] **Проверьте данные Mini Apps и Login Widget.** До использования ID пользователя получите через `relega-telegram-webapp` тип `VerifiedInitData` для Mini Apps или `VerifiedLoginWidget` для Login Widget.
- [ ] **Права на этапе компиляции:** закрывайте админские маршруты через `.authorize(check, on_deny)` и требуйте `Grant<Admin>` в сигнатурах обработчиков.

## 6. Команды, тесты и наблюдаемость

- [ ] **Синхронизируйте меню команд.** Вызовите `.sync_commands()` у `PollingApp` или `.sync_commands(CommandSyncConfig::new())` у `Polling`. Для многоязычных меню используйте `CommandLocalizer`.
- [ ] **Оффлайн-проверка ключевых сценариев:** прогоняйте `relega_testing::conversation()` и снэпшоты `DialogDriver` в CI перед выкаткой (см. [Тестирование](/relega/ru/docs/testing/)).
- [ ] **Метрики и структурные логи:** включите JSON-логи `tracing`, Prometheus `MetricsSink` (`feature = "metrics"`) и дашборд [`examples/grafana/relega.json`](https://github.com/bondiano/relega/blob/main/examples/grafana/relega.json).
- [ ] **Живая диагностика:** включите `route_heatmap(true)` и `flight_recorder(capacity)`, если используете `relega-observer` в эксплуатации.
