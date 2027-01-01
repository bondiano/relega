---
title: "Руководство по эксплуатации Relega"
description: "Практическое руководство по развёртыванию, плавному завершению, обновлениям и восстановлению: polling, вебхуки, базы данных и супервизия."
sidebar:
  label: "Деплой и эксплуатация"
---

Практическое руководство по развёртыванию, плавному завершению, обновлениям и восстановлению: polling, вебхуки, базы данных и супервизия.

---

## 1. Режим Polling (`relega` + `tokio`)

### Переменные окружения

| Переменная | Обязательна | Назначение |
| --- | --- | --- |
| `BOT_TOKEN` | Да для `polling_from_env()` | Токен Telegram Bot API. Исключите его из вывода программы и журналов запросов. |
| `BOT_API_BASE_URL` | Нет | Переменная приложения. Прочитайте её явно и вызовите `ReqwestTransport::builder(token).base_url(url).build()?`, чтобы заменить `https://api.telegram.org`. |
| `DATABASE_PATH` / `RELEGA_PG_URL` | Нет | В приложении прочитайте путь к файлу SQLite или URI подключения к PostgreSQL и передайте его хранилищу. |

### Запуск и получение первого обновления

1. Включите `tokio` вдобавок к стандартным фичам и создайте клиент через `relega::telegram::client_from_token(std::env::var("BOT_TOKEN")?)?`. Повторы настраиваются через `.with_retry(RetryPolicy::telega(), TokioSleeper)`, лимиты — через `.with_transformer(RequestQueue::new(QueueConfig::telegram()))`.
2. Запустите реестр акторов по ключам (`Registry::new(program, default_state)` или `Registry::keyed_with_loader(...)`).
3. Настройте `Polling::new(api, actors)`:
   - Список `allowed_updates` выводится статически из зарегистрированных плагинов (`Program::metadata()`). Передавайте `.allowed_updates(...)`, только если переопределяете его вручную.
   - Для публикации меню команд при старте подключите `.sync_commands(CommandSyncConfig::new())`. Ошибка на этом шаге прерывает запуск до вызова `on_start`.
   - Передайте в `.durable_ingress(...)` адаптер, реализующий `DurableIngress`. Он должен зафиксировать апдейт и квитанцию `(bot_id, update_id)` в `Tx1` до подтверждения приёма. См. [адаптер SQLite](https://github.com/bondiano/relega/blob/main/crates/sqlite/tests/durable_turns.rs) и [отдельный адаптер вебхуков](https://github.com/bondiano/relega/blob/main/crates/sqlite/tests/webhook_durable.rs).
   - Задайте режим подтверждения смещения [`PollingAckMode`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/polling.rs) через `.ack_mode(...)`:
     - `PollingAckMode::OnCompleteBarrier` (по умолчанию): ждёт завершения текущего батча до сдвига `offset`.
     - `PollingAckMode::DurablePipelined { max_in_flight }` сдвигает `offset` после надёжного сохранения и отслеживает границу непрерывной серии завершённых обновлений через `Running::completed_offset()`. Требует `.durable_ingress(...)` или `.cluster_ingress(...)`.
     - `PollingAckMode::InMemoryPipelined { max_in_flight }`: сдвигает `offset` после постановки обновлений в ограниченные почтовые ящики акторов (при `Full` применяет backpressure без пропусков и дренирует активные ходы на `Ctrl+C`; при `SIGKILL` незавершённые ходы в RAM теряются).
4. `Polling::start()` возвращает дескриптор `Running`. В режиме `Polling::new` фоновая задача выполняет `getMe`, `deleteWebhook`, при необходимости синхронизирует команды и вызывает `on_start`. Ошибки запуска и поллинга возвращает `running.wait_until_shutdown().await?`.

> **Примечание:** вызов `deleteWebhook` удаляет любой активный вебхук на этом токене бота. Никогда не запускайте одновременно воркеры polling и вебхука с одним и тем же токеном.

---

## 2. Режим вебхуков (`relega-axum`)

### Обратный прокси и TLS

![Приём вебхуков в продакшене: обратный прокси с TLS, граничные проверки, /healthz и AckBoundary](/relega/diagrams/d2/16-webhook-operations.svg)

Терминируйте TLS 1.2/1.3 на обратном прокси (Caddy, nginx, Envoy или облачном ALB) и проксируйте в процесс Relega только настроенный путь вебхука через loopback или приватную сеть. Эндпоинт `/healthz` оставляйте доступным только оркестратору или балансировщику нагрузки.

```text
Telegram (HTTPS + X-Telegram-Bot-Api-Secret-Token)
   │
   ▼
Reverse Proxy (TLS termination, HTTP/1.1 or HTTP/2, request size cap)
   │  http://127.0.0.1:8080/telegram/webhook
   ▼
relega-axum (`webhook_router` merged with `/healthz` and app routes)
```

### Чеклист настройки

- **Проверка секрета.** Передайте секрет с высокой энтропией в `WebhookConfig::secret_token(...)`. При автоматической настройке он попадает в `setWebhook`. Адаптер вызывает `WebhookHandle::verify_secret` до чтения тела запроса.
- **Ограничение размера тела:** держите `WebhookConfig::max_body_bytes(...)` ограниченным (значение по умолчанию защищает память ещё до парсинга JSON).
- **Готовность (`/healthz`).** `WebhookHandle::health()` вызывает `Actors::health(timeout)` и возвращает `200 OK`, когда сервис готов, либо `503 Service Unavailable` при остановке, перегрузке или недоступности.
- **Семантика приёма и HTTP-статусов:**
  - `200 OK` — приём в память, сохранение на диск или известный дубликат в зависимости от `AckBoundary`. При локальной диспетчеризации подтверждаются и обновления без подходящего ключа сессии.
  - `401 Unauthorized`: отсутствует или не совпадает `X-Telegram-Bot-Api-Secret-Token` (тело запроса вообще не читается).
  - `413 Payload Too Large`: размер тела превышает `max_body_bytes` (запрос отклоняется прямо во время потокового чтения).
  - `503 Service Unavailable`: почтовый ящик актора заполнен, не удалась запись на диск или сервер завершает работу; Telegram повторит доставку позже.
- **Компромисс с ответом прямо в HTTP-вебхуке:** `AckBoundary::InMemory { allow_webhook_reply: true }` позволяет отвечать прямо в HTTP-ответе на вебхук (`WebhookResponder`), но не даёт гарантии надёжного приёма. Используйте надёжный журналируемый приём (без inline-ответа в вебхуке) во всех случаях, когда потеря хода при сбое недопустима.

---

## 3. Плавное завершение (Graceful Shutdown)

Свяжите `SIGINT` и `SIGTERM` с одной согласованной последовательностью дренирования:

1. **Остановите приём.** Для поллинга задайте `.shutdown_timeout(Duration::from_secs(20))` перед `.start()?`. На изменяемом дескрипторе вызовите `running.stop()`, затем `running.wait().await?`. Для вебхуков прекратите принимать новые запросы.
2. **Дождитесь завершения ходов.** Поллинг сам останавливает свой реестр. Если вы управляете реестром напрямую, проверьте результат `actors.shutdown(Duration::from_secs(20)).await` типа `bool`.
   - Любой ход, не завершившийся к истечению дедлайна, передаётся в `Registry::on_unfinished(...)`. Сохраняйте эти полезные нагрузки в `FailureLog` для разбора и однократного повтора после перезапуска.
3. **Завершите фоновые задачи и исходящие очереди:**
   - `let job_report = scheduler.shutdown(Duration::from_secs(10)).await;` (проверьте `unfinished_job_ids` и `timed_out`).
   - `queue.shutdown();` корректно пробуждает все ожидающие исходящие вызовы с ошибкой `ClientError::QueueClosed`.
4. **Сбросьте буферы персистентного хранилища:** корректно освободите `SqliteStore`, `SqliteDurableHost` или `PgPool` до возврата `Ok(())` из `main`.

Выставляйте таймауты остановки контейнера и systemd (`TimeoutStopSec=35s`, Kubernetes `terminationGracePeriodSeconds: 35`) строго больше суммы `actor_grace + scheduler_grace`.

---

## 4. Безопасные обновления и дренирование активных диалогов

### Версионирование схем

- **Сессии (`VersionedSessionStore`):** увеличивайте `SessionCodec::CURRENT_VERSION` при каждом изменении сериализуемых полей и разбирайте старые версии в `decode_version(version, raw)`. Старые записи без обёртки декодируются как `v0`. Ошибка декодирования или неизвестная будущая версия возвращает `SessionError::Codec` и **оставляет исходные сохранённые байты нетронутыми**, поэтому откат не теряет данные.
- **Флоу и диалоги (`relega-flow`):** конверты `FlowInstance` несут и `envelope_version`, и `data_version`, а идентификаторы шагов используют отвязанные имена сериализации (`#[step("wire_name")]`). Никогда не читайте частично более новую неподдерживаемую версию.
- **Ревизии callback:** полезные нагрузки callback в диалогах содержат обязательную ревизию рендера в base36 (`dlg:<dialog>:<window>@<rev>:<action>`), поэтому кнопки, отрисованные до обновления, не могут изменить более новую ревизию состояния.

### Дренирование перед удалением старой схемы

Когда нужно убрать поддержку устаревшей версии данных `SessionCodec` или `Flow`:

1. **Выкатите версию с двойным чтением (`N`):** декодируйте и `v(N-1)`, и `vN`, но на каждом переходе записывайте уже `vN`.
2. **Дренируйте или мигрируйте оставшиеся записи `v(N-1)`:**
   - Либо дождитесь естественного истечения логического `ttl` флоу (полного времени жизни по настенным часам с момента создания), пока неактивные диалоги закроются сами, либо проведите разовый миграционный проход через `KeyValueStore::scan_all`, переписывая оставшиеся записи `v(N-1)` через `compare_and_set`.
   - Для немедленного жёсткого переключения без миграции остановите приём, завершите активные ходы, убедитесь, что не осталось ни одной активной записи `v(N-1)` (или осознанно заархивируйте либо сбросьте их), и запустите новый бинарник.
3. **Выкатите версию `N+1`:** удаляйте ветку декодера `v(N-1)` только после того, как на шаге 2 не останется ни одной записи.

---

## 5. Восстановление БД, эффекты `Unknown` и ручной повтор

### SQLite (`relega-sqlite`)

- Всегда размещайте файл `.sqlite3` на локальной POSIX-файловой системе (никогда на NFS/SMB). `SqliteStore` и `SqliteDurableHost` включают режим `WAL` и проверяют `PRAGMA synchronous = FULL` на каждом соединении.
- Делайте резервные копии работающей БД через онлайн-API бэкапа SQLite (`sqlite3 bot.db ".backup bot-backup.db"`), а не копированием сырых файлов во время записи; при офлайн-копировании переносите `.sqlite3`, `-wal` и `-shm` вместе после чистой остановки.
- После аварийного завершения ОС (`SIGKILL` или пропадание питания на файловой системе, соблюдающей барьеры записи) перезапуск процесса на том же файле автоматически проигрывает WAL, восстанавливает незавершённые записи надёжного inbox в порядке следования и сохраняет тикеты дедупликации `(bot_id, update_id)` даже при пропусках в номерах.

### Сверка `EffectStatus::Unknown`

Когда сетевой таймаут или сбой происходит **после** отправки неидемпотентного вызова API (например, `sendMessage` или `refundStarPayment`) и **до** записи его ответа:

1. Доменный коммит остаётся сохранённым (`Committed`), а эффект в outbox получает статус `EffectStatus::Unknown`.
2. Пока сохраняется статус `Unknown`, зависимые отправки блокируются (`BlockedByUnknown`). Повторная доставка входа не позволяет установить результат внешней операции.
3. До вызова `reconcile_unknown` сверьтесь с журналом получателя. При подтверждённой доставке выберите `ReconcileAction::ConfirmDelivered`, только при подтверждённом отсутствии операции — `ReconcileAction::RequeuePending`, при окончательном отказе — `ReconcileAction::MarkFailed`.

### Просмотр и повтор записей `FailureLog`

1. Вне пользовательских маршрутов запросите список упавших или прерванных по таймауту ходов через `failure_log.list_all(page_size).await?`.
2. Устраните исходный сбой или проблему с правами доступа.
3. Вызовите `ManualReplayer::replay_all(&failure_log, page_size, authorize_fn, replay_fn).await?`.
   - Записи, для которых `authorize_fn` отказывает в доступе (например, после отзыва роли), остаются помеченными как `unauthorized` и не выполняются.
   - Успешные записи удаляются из `FailureLog`.
   - `ReplayOutcome::Failed` обновляет причину и увеличивает `attempts`. `ReplayOutcome::Unreadable` оставляет запись без изменений и добавляет её в отчёт.

---

## 6. Шаблоны развёртывания и ограничения многопроцессной работы

### Выбор топологии развёртывания

| Топология | Хранилище / координация | Лимит процессов | Что переживает сбой |
| --- | --- | --- | --- |
| Один процесс + память | `Registry` (в памяти) | **1 процесс** | Ничего после перезапуска; только best-effort |
| Один процесс + SQLite | `SqliteStore` / `SqliteDurableHost` | **1 процесс бота** на файл БД (воркеры планировщика могут делить файл через CAS) | Сессии, счётчики, напоминания, надёжные inbox, outbox и квитанции |
| Несколько воркеров + PostgreSQL | `PostgresKvStore` / `PostgresDurableHost` | **N воркеров** на одной БД с фенсингом `OwnerEpoch` и CAS | Всё то же, что в SQLite, плюс переключение между воркерами и общий захват задач расписания |
| Реплицируемый кластер | `relega-cluster-net` (3 или 5 голосующих узлов + воркеры, TCP+mTLS) | **3+ голосующих узла** (переживает отказ меньшинства; кворум 2 из 3) | Реплицированный кворумом inbox, снимки состояния, передача владения и захваты внешней доставки |

> **Правило для нескольких процессов:** никогда не запускайте два цикла polling для одного токена бота и не подключайте двух независимых писателей без фенсинга `OwnerEpoch` (`VersionedSessionStore::claim_owner`) или транзакционного CAS (`PostgresDurableHost` / `ClusterNode`).

### Минимальный `systemd`-сервис (один хост)

```ini
[Unit]
Description=Relega Telegram Bot
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=relega
Group=relega
WorkingDirectory=/var/lib/relega
EnvironmentFile=/etc/relega/bot.env
ExecStart=/usr/local/bin/my-relega-bot
Restart=on-failure
RestartSec=3s
KillSignal=SIGINT
TimeoutStopSec=35s
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/relega

[Install]
WantedBy=multi-user.target
```

### Готовые Deploy Kits (`deploy/` и `relega new --deploy`)

Готовые шаблоны развёртывания лежат в каталоге [`deploy/`](https://github.com/bondiano/relega/tree/main/deploy), а команда `relega new --deploy docker|compose|k8s|all` генерирует их под выбранный проект и хранилище:

- **Многоступенчатый контейнер ([`deploy/Dockerfile`](https://github.com/bondiano/relega/blob/main/deploy/Dockerfile)):** цель `runtime-distroless` (`gcr.io/distroless/cc-debian12:nonroot`) для минимального образа и `runtime-cluster` (non-root Debian slim с `curl`) для Kubernetes `preStop` дренирования кластера.
- **Стек с наблюдаемостью ([`deploy/docker-compose.yml`](https://github.com/bondiano/relega/blob/main/deploy/docker-compose.yml)):** бот, PostgreSQL 17 (`pgvector`), Valkey 8 / Redis, Jaeger v2 (OTLP HTTP `4318`), Prometheus и Grafana с предзагруженным дашбордом [`examples/grafana/relega.json`](https://github.com/bondiano/relega/blob/main/examples/grafana/relega.json).
- **Helm-чарт Kubernetes StatefulSet ([`deploy/helm/relega/`](https://github.com/bondiano/relega/tree/main/deploy/helm/relega)):** `StatefulSet` на 3 голосующих узла `relega-cluster-net`, headless Service с DNS-сидами (`SeedEndpoint::HostPort`), mTLS-секреты, `PodDisruptionBudget` для сохранения кворума, пробы `/healthz` и `/readyz`, а также `lifecycle.preStop` с вызовом `POST /_relega/cluster/drain`.

```sh
# Создать новый проект сразу с Docker, Compose и манифестами Kubernetes:
relega new my-agent --template agent --storage postgres --otel --deploy all

# Или отрендерить Helm-чарт из репозитория:
helm template relega deploy/helm/relega --set image.repository=ghcr.io/your-org/relega-bot
```

При использовании SQLite или `DiskReplicaStore` примонтируйте постоянный том в `/var/lib/relega`, а пробу готовности оркестратора направьте на `GET /readyz` (или `GET /healthz` для режима вебхуков).
