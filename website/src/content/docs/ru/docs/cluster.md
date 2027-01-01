---
title: "Распределённое выполнение и реплицируемые кластеры"
description: "Как в кластере Relega работают кворумная запись, передача владения, снимки и доставка внешних эффектов."
sidebar:
  label: "Распределённые кластеры"
---

Relega запускает одну и ту же типизированную доменную логику в одном процессе, в детерминированном симуляторе в памяти или в живом многопроцессном TCP+mTLS кластере. Локальный `Registry` не реплицирует акторов в фоне: распределённое выполнение выбирается явно на уровне хоста, с понятными границами кворума, изоляции эпох и доставки.

## 1. Адресуемые домены и чистые агрегаты

Модуль [`relega_core::domain`](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs) моделирует состояние независимо от расположения хоста:

- **`Address { namespace, id }`** называет сущность на протяжении перезапусков процесса и перемещений воркеров.
- **`Aggregate::decide(&state, &command)`** проверяет команду и без какого-либо ввода-вывода возвращает факт в прошедшем времени или типизированный бизнес-отказ.
- **`let next = Aggregate::evolve(&state, &event);`** детерминированно вычисляет и возвращает следующее состояние.
- **Локальная `Entity`** хранит в RAM последнюю квитанцию и не более одного ожидающего факта: идентичный повтор возвращает `Duplicate`, изменённая нагрузка возвращает `Conflict`, более старый ID возвращает `Stale`, а вторая команда при неподтверждённом факте возвращает `Pending` (см. [`examples/room`](https://github.com/bondiano/relega/blob/main/examples/room/README.md)).
- **Партиции сущностей** в [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) привязывают квитанции к `(namespace, entity_id, command_id)` со сверкой получателя и байтов нагрузки, а устаревшие квитанции очищают командой `Command::PruneReceipts`.

## 2. Sans-I/O ядро протокола (`relega-cluster`)

Крейт [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) собирается в режиме `#![no_std]` с `alloc` и имеет **ноль внешних зависимостей** (это контролирует `cargo relega graph`, включая тесты).

- **`Replica::step(&mut self, event: Event) -> Vec<Action>`** и **`LogReplica`** реализуют конвейерный Multi-Paxos (`pipeline_window = 32`), отслеживают предложения по `ProposalId { worker, seq }`, обрабатывают `TransferLeadership` и проверяют доступность узлов.
- **Согласованность чтения.** По умолчанию `leader_lease_ticks = None` и `ReadIndex` запрашивает подтверждение кворума. Действующий лидер может обойтись без записи в WAL. При первом чтении может понадобиться `Command::Barrier`. При ненулевом сроке аренды лидер с действующей арендой и актуальным журналом может ответить локально. Этот режим предполагает ограниченный дрейф часов (`max_clock_drift_ppm`) и более длительную задержку перед выборами на остальных узлах.
- **Реплицируемый конечный автомат акторов (`Machine`):** упорядочивает команды внутри партиции, проверяет `Command::is_batchable()` в `Replica`, `Machine` и `codec`, поддерживает атомарный внутришардовый `Command::AtomicBatch`, политики `ExhaustedPolicy::{Pause, AutoDeadLetter}` (`DeadLetterHead`/`ResetAttempts`/`ReplayDeadLetter`) и реплицируемые через консенсус заявки на неидемпотентную доставку (`ClaimIntent`/`ReleaseIntentClaim`/`MarkIntentUnknown`/`ReconcileIntent`).
- **Детерминированная симуляция (`sim::Network`):** управляет направленной матрицей линков, задержками записи диска, падениями между заменой `.snap` и сбросом `.wal`, нулевыми оборванными хвостами WAL, дрейфом часов ±15% и паузами на 200 тиков. Проверена на **10 000 DST-сидов** (`54 986` слотов, `79 149` линеаризуемых чтений) и в BFS на **6 001 состояние** поверх реального `Replica` ([`crates/cluster/tests/dst_chaos.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/dst_chaos.rs)).

Граница между протоколом и драйвером описана в [ADR ядра кластера](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md).

<a id="3-live-tcpmtls-cluster-relega-cluster-net"></a>

## 3. Живой TCP+mTLS кластер (`relega-cluster-net`)

![Многослотовый консенсус Paxos на голосующих узлах TCP+mTLS и DiskReplicaStore с fsync](/relega/diagrams/d2/04-paxos-consensus-disk.svg)

![Живая передача владения, изоляция эпох и внешние заявки на доставку](/relega/diagrams/d2/05-handoff-fencing-delivery.svg)

[`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) запускает `relega-cluster` в реальных процессах ОС поверх Tokio:

- **Журнал и снимки (`DiskReplicaStore` / `NodeGroupWal`).** Групповая запись объединяет несколько шардов под одним барьером `F_FULLFSYNC` (macOS) или `fdatasync` (Linux). При компакции хранилище заменяет `.snap` через временный файл, `fsync`, переименование и синхронизацию каталога, затем заменяет `.wal`. При восстановлении оно обрабатывает нулевые хвосты и отклоняет повреждённый `.boot` или повторный вход голосующего узла с пустым диском.
- **Строгий mTLS 1.3, горячая ротация сертификатов и бинарный Wire v4 (`tls`, `wire`):** разрешает только TLS 1.3, проверяет `NodeId` чистым Rust ASN.1 DER-парсером по `Subject CN` и `SAN`, обновляет сертификаты и CA-бандлы на лету без перезапуска (`ReloadableTlsMaterial`), согласует версии `4`/`3` в `Hello`/`JoinAck` и разделяет управляющие пакеты консенсуса/SWIM и крупные чанки `InstallSnapshot` по приоритетным очередям.
- **Активный SWIM, форвардинг на лидера, DNS-сиды и операции в Kubernetes (`discovery`, `placement`, `config`):** выполняет прямые и непрямые пробы `SwimPing`/`SwimPingReq`/`SwimAck` с переходом `Suspect → Dead`, случайный O(1) fan-out gossip, инкремент incarnation при смене IP по DNS, пересылку записей текущему лидеру, загрузку `RELEGA_CLUSTER_*`/`RELEGA_TLS_*` и передачу акторов и лидерства через `ClusterNode::graceful_drain` в хуке `preStop`.
- **Точки инъекции (`PeerTransport`, `ClusterFs`):** без ветвлений `cfg(test)`, чтобы продакшен-код и однопоточные детерминированные симуляции `turmoil` исполняли один и тот же драйвер.
- **Голосующие узлы и неголосующие воркеры:** кворумы из трёх или пяти голосующих узлов фиксируют слоты консенсуса, а неголосующие воркеры выполняют прикладные обработчики вне цикла консенсуса.
- **Живая передача владения и изоляция эпох:**
  - Плановая передача: `Drain` останавливает запуск новых ходов на старом владельце при продолжающемся приёме входов, затем `Activate` переводит владение на преемника под более высокой эпохой (либо `Abort` отменяет переход, если целевой узел отклоняет версию схемы).
  - Внеплановый перехват: `Recover` отсекает эпоху прежнего владельца и аннулирует активные тикеты, поэтому запоздалые предложения `Finish` возвращают `Rejected(Stale)`.
  - Снимки состояния и очереди мигрируют через журнал; открытые сокеты, задачи Tokio и незавершённые `Future` остаются локальными для каждого процесса.
- **Опциональная автомиграция (`AutoMigrationController`):** выключена по умолчанию; при явном включении с настроенными порогами и паузами запускает плановые передачи владения между воркерами с гистерезисом против пинг-понга.

## 4. Реконфигурация Joint Consensus и компакция журнала

Определена в [ADR по реконфигурации и компакции](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-reconfig-compaction.md) и проверена на топологиях `3 -> 3`, `3 -> 5` и `5 -> 3`:

- **Двухэтапная фиксация Joint Consensus:** состав участников меняется по схеме `Single(old) -> Joint { old, new } -> Single(new)`. В состоянии `Joint` каждое решение требует двойного большинства (в старой и в новой конфигурации). После завершения выведенные голосующие узлы немедленно прекращают голосовать. При безвозвратной потере прежнего большинства оставшиеся узлы никогда не подделывают замещающий кворум.
- **Компакция журнала консенсуса:** `Event::Compact(up_to_slot)` / `ClusterNode::compact_shard` атомарно сжимает зафиксированные слоты консенсуса, сохраняя активные обещания раундов, тикеты, эпохи владельцев и квитанции.
- **Аутентифицированный чанковый `InstallSnapshot`:** отставшие или новые голосующие узлы догоняют кластер по компактному снимку соседа через аутентифицированные чанки. Поддельные фреймы `InstallSnapshot` от неголосующих воркеров или выведенных голосующих узлов отклоняются.

## 5. Материализованное хранилище Bifrost, `ClusterDurableHost`, онлайн-сплит и саги (`relega-cluster-store`)

[`relega-cluster-store`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/README.md) добавляет ACID-движок `redb` поверх `relega-cluster-net`, снимая ограничение в 16 MiB на снимок в RAM и подключая `OmniRuntime`, `relega-agent` и `GraphRunner` напрямую к реплицируемому кластеру:

- **`RedbShardStore` и потоковые MVCC-снимки:** детерминированно материализует зафиксированные записи `Command::OpaqueLog` в таблицы `redb` по шардам и передаёт снимки объёмом свыше 500 MiB (50 000 ключей) ограниченными чанками без клонирования состояния в памяти.
- **`ClusterDurableHost` и `ClusterWorkerPool`:** полный паритет контракта [`DurableHost`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs) (двутранзакционные ходы, реплицированные заявки доставки с 0-RTT путём для `supports_dedup`, возобновляемые потоки фактов, общие подписки, реплицированные расписания, автоочистка и HRW-поиск грязных ключей).
- **Мета-шард 0 и онлайн-сплит/мердж шардов:** хранит таблицу маршрутизации (`ShardId: u32`, `ShardEpoch`), выполняет двухфазный линеаризуемый `OnlineShardManager::{split_shard, merge_shards}` с фенсингом `SetShardFence` / `ClusterError::ShardMoved` и кластерную координацию автомиграции (`ClusterMigrationCoordinator` + `MigrationCancelGuard`).
- **Межшардовые саги:** `DurableSagaCoordinator` и `LedgerAccountClient` реализуют двухфазное резервирование (`Reserve -> Confirm / Compensate`) поверх `StepJournal` и `AwakeableRegistry`.

## 6. Внешняя доставка за пределы кластера

Побочные эффекты, выходящие за границы кластера, ведёт [`ExternalDeliveryWorker`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/delivery.rs):

- Каждое исходящее намерение получает стабильный `DeliveryId { key, seq, index }`, который переживает передачу владения и переподключения воркеров.
- Для неидемпотентных получателей (`supports_dedup() == false`) воркер фиксирует в консенсусе `ClaimIntent` до вызова внешнего API; дедуплицирующие получатели идут по быстрому 0-RTT пути.
- Явный отказ `DeliveryOutcome::Rejected` (например, HTTP 429) чисто снимает заявку, поэтому повторная отправка проходит без блокировки в `Unknown`.
- Если неидемпотентный получатель теряет ответ после отправки, намерение переходит в консенсусный статус `Unknown` и блокирует повторную отправку даже после failover на другой узел до явной авторизованной сверки `reconcile_unknown`.

## 7. Мост кластера с Telegram (`relega-cluster-telegram`)

[`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) соединяет вебхуки Telegram, однопоточный long polling и исходящую доставку Bot API с `ClusterNode`, сохраняя строгую изоляцию типов Telegram от `relega-cluster-net` (проверяется через `cargo relega graph`).

## 8. Пятиуровневая верификация и бенчмарки

Подробности приведены в [принятом ADR v0.4.0](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/v040-bifrost-distributed-production.md):

1. **Уровень 1 (TLA+ / TLC и NDJSON `TraceSpec`):** свыше `1.77B` состояний в 9 исчерпывающих прогонах (`0` нарушений), строгая проверка живости `WF_vars` без `-deadlock`, 5-узловой Joint Consensus с `MaxCrashes = 2` и автоматическая сверка трасс Rust в TLC (`cargo relega tla && cargo relega tla --trace`).
2. **Уровень 2 (детерминированная симуляция DST и BFS):** `10 000` DST-сидов (`54 986` слотов, `79 149` чтений, `1 250` цепочек `3->5->3->3` с двойными падениями) и BFS на `6 001` состояние поверх `Replica` (`crates/cluster/tests/dst_chaos.rs`).
3. **Уровень 3 (`turmoil` и Crash-FS):** однопоточные детерминированные симуляции `turmoil` с моделью page-cache/`fsync` в `CrashModelingClusterFs` и `redb::StorageBackend` (`turmoil_chaos.rs`, `turmoil_crash_sim.rs`).
4. **Уровень 4 (многопроцессные сбои и Linux Docker):** 5 реальных процессов ОС, направленный TCP fault-proxy, `SIGKILL`, `SIGSTOP`/`SIGCONT`, горячая ротация mTLS, проверка линеаризуемости и циклов DSG и аудит нулевых дублей внешнего приёмника, плюс Linux `tc netem`, `iptables` и 4 MiB `tmpfs ENOSPC`.
5. **Уровень 5 (честные бенчмарки и soak):** живой кластер с mTLS + `F_FULLFSYNC` + `redb` (`2 825–3 277 ops/s`, ускорение `3.8x–4.4x` к v0.3), `ReadIndex` `p99 = 0.48 ms` (`0` WAL/fsync), деградация multi-voter `11.8%`, потоковый снимок `544 MiB` на `36.6 MiB/s` и 10-минутный soak (`26` FDs без роста, `19.3 MiB` RSS, `11.8 MiB` диска).
