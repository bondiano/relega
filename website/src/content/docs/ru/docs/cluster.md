---
title: "Распределённое выполнение и реплицируемые кластеры"
description: "Relega запускает одну и ту же типизированную доменную логику в одном процессе, в детерминированном симуляторе в памяти или в живом многопроцессном TCP+mTLS кластере. Локальный…"
sidebar:
  label: "Распределённые кластеры"
---

Relega запускает одну и ту же типизированную доменную логику в одном процессе, в детерминированном симуляторе в памяти или в живом многопроцессном TCP+mTLS кластере. Локальный `Registry` не реплицирует акторов в фоне: распределённое выполнение выбирается явно на уровне хоста, с понятными границами кворума, изоляции эпох и доставки.

## 1. Адресуемые домены и чистые агрегаты

Модуль [`relega_core::domain`](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs) моделирует состояние независимо от расположения хоста:

- **`Address { namespace, id }`** называет сущность на протяжении перезапусков процесса и перемещений воркеров.
- **`Aggregate::decide(&state, &command)`** проверяет команду и без какого-либо ввода-вывода возвращает факт в прошедшем времени или типизированный бизнес-отказ.
- **`Aggregate::evolve(&mut state, &event)`** детерминированно применяет факт.
- **Локальная `Entity`** хранит в RAM последнюю квитанцию и не более одного ожидающего факта: идентичный повтор возвращает `Duplicate`, изменённая нагрузка возвращает `Conflict`, более старый ID возвращает `Stale`, а вторая команда при неподтверждённом факте возвращает `Pending` (см. [`examples/room`](https://github.com/bondiano/relega/blob/main/examples/room/README.md)).
- **Партиции сущностей** в [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) привязывают квитанции к `(namespace, entity_id, command_id)` со сверкой получателя и байтов нагрузки, а устаревшие квитанции очищают командой `Command::PruneReceipts`.

## 2. Sans-I/O ядро протокола (`relega-cluster`)

Крейт [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) собирается в режиме `#![no_std]` с `alloc` и имеет **ноль внешних зависимостей** (это контролирует `cargo relega graph`, включая тесты).

- **`Replica::step(&mut self, event: Event) -> Vec<Action>`** синхронно обрабатывает одно событие протокола, не касаясь часов, сокетов, файлов и Tokio.
- **Многослотовый консенсус Paxos:** подготавливает раунды голосования, собирает кворумы `Promise` и `Accepted`, буферизует зависимые сетевые ответы до подтверждения `Persisted(id)` от драйвера и останавливается при ошибках записи.
- **Реплицируемый конечный автомат акторов (`Machine`):** упорядочивает команды внутри партиции, ведёт очереди входов по ключам, эпохи владельцев, зафиксированные снимки, тикеты выполнения и упорядоченные исходящие намерения.
- **Детерминированная симуляция (`sim::Network`):** управляет доставкой сообщений, потерями, перестановками, сетевыми разделами, крашами, виртуальными дисками и виртуальным временем в одном процессе. В [`crates/cluster/tests/dst_chaos.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/dst_chaos.rs) она объединена с 64-seed Deterministic Simulation Testing (DST) и встроенным в Rust исчерпывающим BFS-проверщиком моделей.

Граница между протоколом и драйвером описана в [ADR ядра кластера](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md).

<a id="3-live-tcpmtls-cluster-relega-cluster-net"></a>

## 3. Живой TCP+mTLS кластер (`relega-cluster-net`)

![Многослотовый консенсус Paxos на голосующих узлах TCP+mTLS и DiskReplicaStore с fsync](/relega/diagrams/d2/04-paxos-consensus-disk.svg)

![Живая передача владения, изоляция эпох и внешние заявки на доставку](/relega/diagrams/d2/05-handoff-fencing-delivery.svg)

[`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) запускает `relega-cluster` в реальных процессах ОС поверх Tokio:

- **Атомарное сохранение с `fsync` (`DiskReplicaStore`):** сохраняет версионированное состояние реплики с CRC32 через запись во временный файл, `fsync` и атомарное переименование в каталоге до возврата `Persisted` реплике. Пустые или повреждённые диски отклоняются, чтобы узел не вернулся в кластер с чистыми обещаниями голосования.
- **Аутентифицированный межузловой транспорт (`tls`, `wire`):** ограниченные по длине RPC-фреймы поверх mutual TLS 1.3 с проверкой лимитов фрейминга по принципу fail-closed и валидацией рукопожатия.
- **Обнаружение узлов, DNS-сиды и размещение (`discovery`, `placement`):** сиды узлов поддерживают как фиксированные адреса (`SeedEndpoint::Addr`), так и динамические DNS-записи `host:port` (`SeedEndpoint::HostPort`, например FQDN подов headless Service в Kubernetes `StatefulSet`). `DnsDiscoveryConfig` и `HostResolver` (`TokioHostResolver`) повторяют резолв на старте при загрузке соседей, периодически обновляют IP в фоне и закрывают устаревшие соединения при смене IP пода. Протокол членства SWIM отслеживает достижимость узлов, а SHA-256 Highest Random Weight (HRW) детерминированно ранжирует кандидатов на владение. Право на выполнение даёт только зафиксированный кворумом `Claim`: сама по себе сетевая достижимость никогда не разрешает запись.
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

## 5. Внешняя доставка за пределы кластера

Побочные эффекты, выходящие за границы кластера, ведут [`ExternalDeliveryWorker`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/delivery.rs) и [`DiskClaimLog`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/disk.rs):

- Каждое исходящее намерение получает стабильный `DeliveryId(key, seq, effect_index)`, который переживает передачу владения и переподключения шлюза.
- Перед обращением к удалённой системе воркер записывает на диск предварительную заявку на отправку.
- Если дедуплицирующий получатель подтверждает доставку, воркер фиксирует `Ack` и продвигает голову очереди намерений.
- Если неидемпотентный получатель теряет ответ, заявка остаётся на диске в статусе `Unknown`, блокируя зависимые отправки по этому ключу до явной сверки оператором.

## 6. Мост кластера с Telegram (`relega-cluster-telegram`)

[`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) соединяет вебхуки Telegram, однопоточный long polling и исходящую доставку Bot API с `ClusterNode`, сохраняя строгую изоляцию типов Telegram от `relega-cluster-net` (проверяется через `cargo relega graph`).

## 7. Формальная верификация и бенчмарки

- **TLA+ / TLC (`specs/tla/`):** спецификации [`RelegaConsensus.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaConsensus.tla), [`RelegaOwnershipHandoff.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaOwnershipHandoff.tla) и [`RelegaReconfigCompaction.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaReconfigCompaction.tla) проверены в TLC (0 нарушений безопасности на более чем 105M состояний; запуск: `cargo relega tla`).
- **Исполняемая верификация:** 64-seed DST и исчерпывающий BFS ([`crates/cluster/tests/dst_chaos.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/dst_chaos.rs)), проверка линеаризуемости Wing-Gong (Jepsen), валидация трасс TLA+, асимметричные сетевые разделы и фаззинг сетевого протокола и диска ([`crates/cluster-net/tests/distributed_verification.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/distributed_verification.rs)).
- **Бенчмарки:** нагрузка на акторов в release-режиме, масштаб в 100k ключей, изоляция и автомиграция запускаются через `cargo relega bench` ([`crates/cluster-net/tests/cluster_bench.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/cluster_bench.rs)).
