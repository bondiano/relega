---
title: "Архитектура Relega"
description: "Архитектура разделяет прикладные решения, владение состоянием и канальный ввод-вывод. Прикладные решения переносятся между каналами и рантаймами. Модель владения состоянием…"
sidebar:
  label: "Архитектура"
---

Архитектура разделяет **прикладные решения**, **владение состоянием** и **канальный ввод-вывод**. Прикладные решения переносятся между каналами и рантаймами. Модель владения состоянием задаёт, какие сбои приложение способно пережить. Канальные адаптеры переводят внешние протоколы в типизированные события и обратно.

| Что вы строите | Приложение | Владелец и исполнение | Что переживает сбой |
| --- | --- | --- | --- |
| Небольшой датчик | [Агрегат комнаты](https://github.com/bondiano/relega/blob/main/examples/room/src/lib.rs) | [Локальная сущность](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs), синхронный вызов | Последняя квитанция и один ожидающий факт на время жизни сущности |
| Текстовый бот | [Сцена регистрации](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs) и прикладные плагины | Прямой актор или по одному актору на ключ в [реестре Tokio](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) | Состояние переживает одно событие и может пережить разрыв соединения; перезапуск процесса сбрасывает состояние в памяти |
| Одноузловой или SQL-сервис с персистентностью | Чистое решение и отложенные эффекты ([Хранилище](/relega/ru/docs/storage/), [Сообщения](/relega/ru/docs/messaging/)) | [`SqliteDurableHost`](https://github.com/bondiano/relega/blob/main/crates/sqlite/src/durable.rs) (WAL, `synchronous=FULL`) или [`PostgresDurableHost`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md) (PostgreSQL 17) | Принятые входы, квитанции, версионированное состояние, возобновляемые потоки фактов, атомарные расписания, контрольные точки CRC32 и записи `Unknown` в outbox при падениях процесса ОС |
| Реплицируемый многопроцессный сервис | Комната, аутентифицированный WebRooms или чат с регистрацией | [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) (3 или 5 голосующих узлов по TCP+mTLS и `DiskReplicaStore` с `fsync`) | Упорядоченные кворумом входы, снимки состояния, отсечённые эпохи, живая передача владения, реконфигурация Joint Consensus и внешние заявки на доставку |

Пути вызовов в Rust разделены явно. Локальный `Registry` не реплицирует акторов незаметно в фоне. Воркер кластера явно загружает зафиксированный снимок, выполняет прикладную логику вне цикла консенсуса и выносит результат на голосование.

## Агенты с состоянием и выполнение акторов

Агентом в Relega называют программу, состояние которой живёт дольше одного события. Приложение задаёт тип состояния `S`, тип события `M` и ключ `K`, определяющий конкретный экземпляр. Общая программа [`Program<S, E, D, M>`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) обрабатывает события с зависимостями `D` и возвращает ошибки типа `E`. Актор [`Actor<S, M>`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) владеет состоянием одного экземпляра, выполняет по одному ходу за раз и заменяет состояние только при `Change::Set`.

**Локальное выполнение.** Приложение может вызывать `Actor::receive` напрямую, как в [тесте счётчика](https://github.com/bondiano/relega/blob/main/crates/core/tests/agents.rs). Для конкурентных агентов [`Registry::keyed`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md#application-events) отображает каждое событие в ключ, создаёт по одному владельцу на активный ключ и подаёт события из ограниченной FIFO-очереди. [Гарантия владения](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/session-actors.md) действует внутри этого реестра. Приём идёт в оперативной памяти, пока не подключён персистентный или кластерный вход.

**Распределённое выполнение.** В [`relega-cluster`](#cluster) и его живом Tokio-драйвере поверх TCP+mTLS [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) реплицируемый журнал упорядочивает входы на реальных дисках с `fsync` (`DiskReplicaStore`) и фиксирует, какая эпоха воркера вправе завершить ход. При [передаче владения](/relega/ru/docs/cluster/#3-live-tcpmtls-cluster-relega-cluster-net) новый воркер подхватывает тот же ключ, снимок состояния и ожидающие входы, одновременно отсекая эпоху прежнего владельца.

![Жизненный цикл актора, приём и супервизия (D2)](/relega/diagrams/d2/02-actor-lifecycle-supervision.svg)
*(Исходник: [`02-actor-lifecycle-supervision.d2`](/relega/diagrams/d2/02-actor-lifecycle-supervision.d2) · [PNG](/relega/diagrams/d2/02-actor-lifecycle-supervision.png))*

<a id="channel-adapters"></a>

## Канальные адаптеры

Ключ определяет, какие события разделяют общее состояние. Адаптер отвечает за чтение входящего события и выбор получателя ответа. Для [теста потоков](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/events.rs) достаточно идентификатора потока и значения. В диалоговых сценариях веб-сервисы, пример устройства, адаптер Discord и тесты Telegram используют одну и ту же [сцену регистрации](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs).

| Адаптер | Входящее событие | Ключ состояния | Цель ответа |
| --- | --- | --- | --- |
| [WebSocket-демо](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md) | Прикладной тип `Input` | Идентификатор диалога, сохраняется при переподключении | Текущее соединение |
| [WebRooms](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md) | Версионированные WS-фреймы `v = 2` | `Address(1, room)` и `Address(2, (room, user))` | Ограниченная очередь на соединение + возобновляемый повтор по курсору / `GET /rooms/{id}/events` |
| [Текст устройства](https://github.com/bondiano/relega/blob/main/examples/room/examples/device.rs) | Декодированный прошивкой текстовый фрейм | Актор, удерживаемый прошивкой | Неблокирующая очередь платы |
| [Датчик устройства](https://github.com/bondiano/relega/blob/main/examples/room/examples/device.rs) | `Visit` с идентификатором команды | Явный адрес комнаты | Факт, удерживаемый до подтверждения |
| [Telegram](https://github.com/bondiano/relega/blob/main/tests/scenes.rs) | Сгенерированный `Update` | `(chat_id, sender_id)` по умолчанию (`by_chat_and_sender`) | `ChatTarget` (включая идентификаторы тем форумов) |
| [Discord](https://github.com/bondiano/relega/blob/main/examples/discord/README.md) | `MESSAGE_CREATE` / `INTERACTION_CREATE` (`relega-discord` и `relega-discord-types`) | `(guild, channel, user)`, личные сообщения `(channel, user)` или явный `(guild, channel)` | Исходный `ReplyTarget` (`ChannelMessage`, `InteractionCallback`, `ComponentUpdate`) |
| [Omni-Channel](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md) | Нормализованное `OmniEvent` из Telegram, Discord и Web | `OmniKey::PerChannel` или общий `OmniKey::LinkedAccount` через `/link <code>` | HTML + клавиатура Telegram, Components V2 / Modals V2 Discord или Web JSON |

![Аутентифицированный WebRooms и поток восстановления (D2)](/relega/diagrams/d2/06-webrooms-recovery-flow.svg)
*(Исходник: [`06-webrooms-recovery-flow.d2`](/relega/diagrams/d2/06-webrooms-recovery-flow.d2) · [PNG](/relega/diagrams/d2/06-webrooms-recovery-flow.png))*

![Автономный поток адаптера Discord (D2)](/relega/diagrams/d2/07-discord-adapter-flow.svg)
*(Исходник: [`07-discord-adapter-flow.d2`](/relega/diagrams/d2/07-discord-adapter-flow.d2) · [PNG](/relega/diagrams/d2/07-discord-adapter-flow.png))*

[Плагин комнаты](https://github.com/bondiano/relega/blob/main/examples/room/src/lib.rs) переиспользуется и текстовым вводом устройства, и WebSocket-сервером. Тест Telegram подключает те же правила регистрации через [`text_scene_with`](https://github.com/bondiano/relega/blob/main/src/telegram/text_scene.rs). HTTP-клиент или сокет нужен только адаптеру. Прямой команде датчика не требуется ни то, ни другое. Правила выбора HTTP, WebSocket, CBOR, MQTT и межкластерного транспорта разобраны в разделе [выбор транспорта](/relega/ru/docs/messaging/#transports).

В [архитектурных решениях (ADR)](/relega/ru/docs/decisions/) описаны [статическая композиция](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/static-bot.md), [симулятор кластера](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md) и контракты для клиента, поллинга и тестов Telegram.

## Команды и доставка

[Адрес](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs) идентифицирует сущность внутри пространства имён приложения. Воркер может смениться, но адрес остаётся прежним. [Комната](https://github.com/bondiano/relega/blob/main/examples/room/README.md) реализует [`Aggregate`](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs): метод `decide` принимает команду `Visit` или возвращает отказ, а метод `evolve` применяет получившееся событие `Visited` без какого-либо ввода-вывода. WebSocket-бот вызывает его как переход диалога, а датчик и симулятор кластера присваивают командам явные идентификаторы.

* Локальная `Entity` хранит в оперативной памяти последнюю квитанцию и не более одного неподтверждённого события. Хост отклоняет новую команду, пока предыдущее событие ждёт подтверждения. Перезагрузка стирает обе записи.
* [Партиция сущностей](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md#entity-partitions-and-delivery) упорядочивает команды и привязывает квитанции к тройке из пространства имён, идентификатора сущности и идентификатора команды. Стандартная партиция Telegram хранит `update_id` в масштабе всего бота. `Finish` записывает снимок состояния и упорядоченные исходящие намерения. Текущий владелец подтверждает головное намерение. Конечный автомат контролирует порядок и полномочия, а вызывающий код передаёт доказательство доставки.

[Тест репликации](https://github.com/bondiano/relega/blob/main/examples/room/tests/replication.rs) проверяет, что одинаковые визиты приводят к идентичному состоянию у локальной сущности и трёх смоделированных реплик после передачи владения. Повторная отправка во внешнюю систему всё равно требует идемпотентного получателя или явной сверки.

Локальный `Ticket` отслеживает принятый ход. Квитанция сущности запоминает её последнее решение. Кластерный тикет разрешает конкретный порядковый номер под одной эпохой владельца. У них разные сроки жизни и разные задачи. Карта областей действия приведена в [справочнике по сообщениям](/relega/ru/docs/messaging/#envelope), а причины ограниченной локальной модели разобраны в [ADR по доменной модели](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/domain.md).

<a id="durable-host"></a>

## Восстанавливаемое выполнение

Реализовано в [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs), [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/src/durable.rs) (SQLite WAL с проверенной `PRAGMA synchronous = FULL`) и [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/durable.rs) и проверено матрицами крашей реальных дочерних процессов ОС, персистентным поллингом и вебхуками Telegram, [`examples/webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md) и [`examples/discord`](https://github.com/bondiano/relega/blob/main/examples/discord/README.md):

![Персистентные двутранзакционные ходы, Unknown в outbox и потоки фактов (D2)](/relega/diagrams/d2/03-durable-turn-outbox-streams.svg)
*(Исходник: [`03-durable-turn-outbox-streams.d2`](/relega/diagrams/d2/03-durable-turn-outbox-streams.d2) · [PNG](/relega/diagrams/d2/03-durable-turn-outbox-streams.png))*

Завершение хода фиксирует состояние, финальную квитанцию, сдвиг курсора входящей очереди, необязательные записи в поток событий, обновления расписаний и отложенные эффекты outbox в **одной транзакции**. Прикладной отказ оставляет состояние домена без изменений, но сдвигает курсор входов. Диспетчер outbox начинает отправку только после завершения хода. Точная схема двух транзакций и границы сбоев описаны в главе [Хранение состояния, сессии и расписание](/relega/ru/docs/storage/).

Прямые плагины всё ещё могут обратиться к внешнему клиенту или поставить ответ в очередь до возврата перехода. Из-за этого транспортная ошибка способна оставить след во внешней системе при неизменном локальном состоянии: оборачивание прямого плагина в транзакцию БД не откатит уже отправленный HTTP-запрос.

У SQLite (`SqliteDurableHost`), PostgreSQL (`PostgresDurableHost`) и реплицируемых дисков кластера (`relega-cluster-net`) есть независимые наборы краш-тестов. Ограниченное флеш-хранилище устройства (`relega-device::FlashStore`) проверено тестами на хосте и кросс-компиляцией под ESP32, а испытания с физическим обрывом питания на реальной плате ведутся отдельно (см. [Руководство по встраиваемым системам и ESP32](/relega/ru/docs/esp32/)). Для каждого адреса выбирайте ровно один источник истины. Необязательное [воспроизведение из журнала событий](/relega/ru/docs/storage/#8-event-sourcing-and-safe-two-phase-compaction) вызывает только чистый `evolve` и не заменяет ни незавершённые эффекты outbox, ни метаданные голосования реплики.

<a id="cluster"></a>

## Граница между протоколом и Tokio

**[Кластерный протокол построен по схеме Sans-I/O](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md).** Метод [`Replica::step(&mut self, event: Event) -> Vec<Action>`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/replica.rs) синхронно обрабатывает одно входящее событие. Реплика не читает системные часы, не запускает задачи и не обращается к сети или диску. При одинаковом начальном состоянии и одинаковой последовательности событий она выдаёт идентичные действия. [Проверка графа](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) запрещает любые зависимости у `relega-cluster` во всех режимах сборки, включая тесты.

| Компонент | Зона ответственности |
| --- | --- |
| [`Replica`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/replica.rs) (на каждый узел и партицию) | Обещания и голоса Paxos, зафиксированный префикс журнала, повторы раундов, проверки живости владельца, реконфигурация Joint Consensus и компакция |
| [`Machine`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/chat.rs) внутри реплики | Упорядоченное применение команд, очереди входов, эпохи владельцев, снимки состояния, курсоры и исходящие намерения |
| Драйвер | Доставка сообщений, запись на диск, таймеры и идентификатор запуска процесса. В детерминированных симуляциях используется [`sim::Network`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/sim.rs), а в живом многопроцессном TCP+mTLS кластере [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) (`DiskReplicaStore` + `ClusterNode` + `ExternalDeliveryWorker`) |
| Актор-воркер | После фиксации `Begin` читает вход и снимок, выполняет прикладной переход и предлагает `Finish`. Пользовательский код работает вне цикла консенсуса |

Драйвер вправе вернуть `Persisted(id)` только после того, как запись завершилась на диске. До этого момента реплика буферизует зависимые сетевые ответы, а при ошибке записи останавливается. После перезапуска реплика восстанавливает с диска журнал, обещания и голоса. При передаче владения новый воркер продолжает работу с зафиксированного снимка и очереди под более высокой эпохой владельца. Задачи Tokio, незавершённые `Future` и открытые соединения остаются локальными для своего процесса.

![Многослотовый консенсус Paxos и реальный fsync на диск (D2)](/relega/diagrams/d2/04-paxos-consensus-disk.svg)
*(Исходник: [`04-paxos-consensus-disk.d2`](/relega/diagrams/d2/04-paxos-consensus-disk.d2) · [PNG](/relega/diagrams/d2/04-paxos-consensus-disk.png))*

![Живая передача владения, изоляция эпох и внешняя доставка (D2)](/relega/diagrams/d2/05-handoff-fencing-delivery.svg)
*(Исходник: [`05-handoff-fencing-delivery.d2`](/relega/diagrams/d2/05-handoff-fencing-delivery.d2) · [PNG](/relega/diagrams/d2/05-handoff-fencing-delivery.png))*

<a id="formal-tla-diagrams"></a>

### Формальные диаграммы процессов TLA+ / TLC

Протоколы консенсуса, владения и реконфигурации Joint Consensus вместе с компакцией формально описаны в [`specs/tla/`](https://github.com/bondiano/relega/blob/main/specs/tla/README.md) (`RelegaConsensus.tla`, `RelegaOwnershipHandoff.tla` и `RelegaReconfigCompaction.tla`) и исчерпывающе проверены в TLC (`cargo relega tla`, 0 нарушений безопасности на более чем 105M состояний). Диаграммы конечных автоматов и трасс ниже **извлечены напрямую из вывода `TLC -dump dot`** с помощью [`specs/tla/export_diagrams.py`](https://github.com/bondiano/relega/blob/main/specs/tla/export_diagrams.py):

![Фактор-граф протокола RelegaConsensus.tla из TLC](/relega/diagrams/tla/consensus-protocol-graph.svg)
*(Исходник: [`RelegaConsensus.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaConsensus.tla) · [`consensus-protocol-graph.dot`](/relega/diagrams/tla/consensus-protocol-graph.dot) · [PNG](/relega/diagrams/tla/consensus-protocol-graph.png))*

![Фактор-граф процесса владения RelegaOwnershipHandoff.tla из TLC](/relega/diagrams/tla/ownership-handoff-graph.svg)
*(Исходник: [`RelegaOwnershipHandoff.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaOwnershipHandoff.tla) · [`ownership-handoff-graph.dot`](/relega/diagrams/tla/ownership-handoff-graph.dot) · [PNG](/relega/diagrams/tla/ownership-handoff-graph.png))*

![Конкретная трасса сбоя и отсечения эпох, проверенная TLC](/relega/diagrams/tla/ownership-tlc-trace.svg)
*(Исходник: [`RelegaOwnershipHandoff.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaOwnershipHandoff.tla) · [`ownership-tlc-trace.dot`](/relega/diagrams/tla/ownership-tlc-trace.dot) · [PNG](/relega/diagrams/tla/ownership-tlc-trace.png))*

<a id="principles-and-workspace-layers"></a>

## Принципы и слои workspace

Relega организована как строго слоистый Rust workspace (`unsafe_code = "forbid"`, `edition = "2024"`, `resolver = "3"`). Зависимости направлены строго сверху вниз по слоям и автоматически проверяются командой `cargo relega graph` ([`xtask/src/graph.rs`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs)).

![Слои workspace и канальная топология (D2)](/relega/diagrams/d2/01-architecture-layers.svg)
*(Исходник: [`01-architecture-layers.d2`](/relega/diagrams/d2/01-architecture-layers.d2) · [PNG](/relega/diagrams/d2/01-architecture-layers.png) · [Все диаграммы](/relega/ru/docs/diagrams/))*

Каждая стрелка соответствует проверенной границе workspace или транспорта. Общий [код профиля](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs) используется в Telegram, WebChat, WebRooms, Discord и примере для ESP32 без привязки нейтральных крейтов к Telegram.

### Крейты workspace

| Слой | Крейт | Ответственность | Ограничения |
| --- | --- | --- | --- |
| Слой 0 | [`relega-telegram-types`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md) | Типы Telegram Bot API, детерминированные serde-кодеки, `method_info`, `update_info`, `ChatId`, `TaggedVariant` | Рантайм-зависимости ограничены `serde` и `serde_json`; линт тотальности запрещает `panic!`/`todo!`/`unimplemented!`/`unreachable!`/`.unwrap(`/`.expect(` |
| Слой 0 | [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) | Протокол репликации, владение акторами, кодек IEEE CRC32, детерминированный симулятор, 64-seed DST и BFS-проверщик моделей | `no_std` с `alloc`, ноль зависимостей; подключается фасадом только в тестах |
| Слой 1 | [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) | Типизированные запросы Telegram, ответы, JSON, бинарные части, inline/платежи/реакции, трансформеры, ретраи и ошибки Bot API | Из workspace зависит только от `relega-telegram-types`; транспорт не привязан к HTTP-библиотекам |
| Слой 1 | [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) | Типизированные события, программы, акторы, агрегаты, контракты сообщений, плагины, маршруты, короткие ожидания, сцены и опциональный детерминированный CBOR (`cbor`) | Без дефолтных фич не имеет рантайм-зависимостей; `cbor` добавляет `cbor4ii` (`no_std`), `telegram` добавляет `relega-telegram-types` |
| Слой 2 | [`relega-device`](https://github.com/bondiano/relega/blob/main/crates/device/README.md) | `#![no_std]` двухслотовый `FlashStore` с CRC32 и Sans-I/O движок сессий MQTT 5 `QoS` 1 | Зависит только от `relega-core` (`cbor`); кросс-компилируется под ESP32-C3/C6/Xtensa |
| Слой 2 | [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) | Переносимый KV, версионированные сессии, общее хранилище, дедупликация, журнал сбоев, расписания, персистентный хост, рабочие процессы и воспроизведение из журнала событий | Зависит только от `relega-core`; без Tokio и Telegram |
| Слой 2 | [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) | Персистентный `Flow`, мультифлоу `FlowRegistry`/композиция/сабфлоу/fork-join, `DurableFlowDriver` и опциональный движок живых диалогов `Dialog` с 9 видами виджетов и вложенными субдиалогами | По умолчанию (`Build::Storage`) зависит только от `relega-core`, `relega-macros`, `relega-storage`, `serde`, `serde_json`, `thiserror` без Tokio и Telegram; опциональная фича `telegram` добавляет `relega-telegram-types`, а `dialog` добавляет `relega-telegram-client` |
| Слой 2 | [`relega-i18n`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md) | Независимые от транспорта каталоги локализации (память/JSON/TOML/каталог), цепочки отката BCP-47, плюрализация для восточнославянских языков и английского, привязка локали в `TurnScope` и опциональные хелперы для Telegram | По умолчанию (`Build::Actors`) зависит только от `relega-core`, `serde_json`, `thiserror`, `toml` без Telegram и Tokio; опциональная фича `telegram` добавляет `relega-telegram-types` и `relega-telegram-client` |
| Слой 2 | [`relega-telegram-webapp`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/README.md) | Разбор `InitData` для Telegram Mini Apps и проверка HMAC-SHA256 / Ed25519 с границей `VerifiedInitData` на уровне типов и `answerWebAppQuery` | `Build::WebApp`; без HTTP, Tokio и SQLite (`cargo relega graph`) |
| Слой 2 | [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md) | Файловый SQLite WAL (`PRAGMA synchronous=FULL`): `SqliteStore` и `SqliteDurableHost` | Зависит только от `relega-core`, `relega-storage`, `rusqlite`; без Tokio и Telegram |
| Слой 2 | [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md) | `PostgresKvStore` и многозаписный `PostgresDurableHost` для PostgreSQL 17 с ограниченным `PgPool` | Подключается явно через `Build::PostgresBackend`; исключён из минимальной, базовой, storage- и Redis-сборок (`cargo relega graph`) |
| Слой 2 | [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md) | `RedisKvStore` для Redis 7.4 и Valkey 8 с атомарным Lua 5.1 CAS и `SCAN` с непрозрачным курсором | Подключается явно через `Build::RedisBackend`; исключён из минимальной, базовой, storage- и PostgreSQL-сборок (`cargo relega graph`) |
| Слой 2 | [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) | Живые Tokio TCP+mTLS голосующие узлы (`ClusterNode`), `DiskReplicaStore` (`fsync`), размещение SWIM/HRW, `Reconfigure` по Joint Consensus, чанковый `InstallSnapshot`, опциональный `AutoMigrationController` и `ExternalDeliveryWorker` | В рантайме зависит только от `relega-cluster`; без Telegram и SQLite |
| Адаптер | [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) | Опциональный мост вебхуков Telegram, однопоточного поллинга и неидемпотентного воркера outbox поверх `ClusterNode` | Изолирован в `Build::ClusterTelegram`; не пропускает типы Telegram в `relega-cluster-net` |
| Макросы | [`relega-macros`](https://github.com/bondiano/relega/blob/main/crates/macros/README.md) | `#[derive(BotCommands)]`, `#[derive(Scene)]`, `#[derive(FlowStep)]`, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]` и `dialog!` | Только стандартный `proc_macro` |
| HTTP | [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) | Общая валидация и ошибки адаптеров | Без сетевого ввода-вывода |
| Адаптер | [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md) | Асинхронный HTTP, TLS и multipart | `relega-telegram-client` и `relega-telegram-http`; работает на Tokio-рантайме приложения |
| Адаптер | [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) | Синхронный HTTP, TLS и multipart | `relega-telegram-client` и `relega-telegram-http`; без Tokio |
| Адаптер | [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) | Очереди по ключам, супервизия, телеметрия, health-проба, `JobRunner`/`Scheduler` и опциональные поллинг Telegram, ядро вебхуков, очередь исходящих запросов, роли, команды и альбомы | Использует `relega-core`; только фича `telegram` добавляет `relega-telegram-client`, `serde_json`, `getrandom` |
| Адаптер | [`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md) | Тонкий HTTP-адаптер вебхуков на Axum 0.8 с пустым `401` без чтения тела и потоковым `413` | Подключается фичей `axum` в `relega`; исключён из минимальной и дефолтной сборок фасада |
| Пример | [`relega-room`](https://github.com/bondiano/relega/blob/main/examples/room/README.md) | Общая сцена регистрации, `GroupRoom`, счётчик посетителей и адаптер устройства ESP32 | В рантайме только `relega-core`; тесты на хосте используют симулятор кластера |
| Пример | [`relega-webchat`](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md) | Анонимное WebSocket-демо | Собирается с отключённой фичей `telegram` и в ядре, и в реестре |
| Пример | [`relega-webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md) | Аутентифицированные комнаты и восстановление `v = 2` на `MemoryDurableHost` / `ClusterNode`, плюс опциональный SQLite WAL (`--features durable`) | Дефолтная сборка не тянет ни Telegram, ни SQLite/rusqlite (`cargo relega graph`) |
| Пример | [`relega-discord-example`](https://github.com/bondiano/relega/blob/main/examples/discord/README.md) | Автономный нативный адаптер Discord API v10 (`relega-discord`, без `twilight`) и опциональный outbox в SQLite (`--features durable`) | Дефолтная сборка не тянет Telegram, `twilight` и SQLite/rusqlite (`cargo relega graph`) |
| Пример | [`relega-omnichannel-example`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md) | Один актор `SupportDeskActor` одновременно в Telegram, Discord и Web (Axum) поверх SQLite со связыванием `/link <code>` | Использует `relega-omni` (`all-channels`), `relega-sqlite` и Axum |
| Пример | [`relega-group`](https://github.com/bondiano/relega/blob/main/examples/group/README.md) | Групповой бот с личными/групповыми/глобальными счётчиками в SQLite, персистентными задачами `/remind` и контекстными меню | Использует `relega-sqlite`, `relega-storage` и `relega-tokio` |
| Пример | [`relega-webhook-example`](https://github.com/bondiano/relega/blob/main/examples/webhook/README.md) | Встроенный вебхук Telegram внутри существующего HTTP-приложения на Axum | Использует `relega` с `default-features = false, features = ["axum"]` |
| Пример | [`relega-restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md) | Пример бронирования ресторана Bella Vista с живыми диалогами, виджетами, встроенным субдиалогом адреса, TOML-каталогами RU/EN и матрицей крашей ОС на SQLite | Использует `relega-flow` (`dialog`) и `relega-i18n` (`telegram`), а в `dev-dependencies` подключает `relega-sqlite` и `relega-testing` (`dialog`) |
| Пример | [`relega-store`](https://github.com/bondiano/relega/blob/main/examples/store/README.md) | Пример магазина с deep links, inline-пагинацией, платежами в Stars и фиате, приоритетом pre-checkout, идемпотентным выполнением заказа и платными медиа | Использует `relega` (`tokio`) и `relega-sqlite` |
| Фасад | [`relega`](https://github.com/bondiano/relega/blob/main/src/lib.rs) | Акторный API с привязками к Telegram | По умолчанию включены `reqwest` и `flow`; фичи `dialog`, `i18n`, `webapp`, `regex`, `ureq`, `tokio` и `axum` включаются независимо |
| Тестирование | [`relega-testing`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) | Прогон сценариев через `Program`, журнал вызовов, проверки состояния, конкурентный `rig` (`tokio`) и `DialogDriver` со снимками рендера и графа (`dialog`) | Дефолтная и `dialog`-сборки обходятся без HTTP и Tokio (`cargo relega graph`); подключается фасадом только для тестов и примеров |
| Инструменты | [`xtask`](https://github.com/bondiano/relega/blob/main/xtask/README.md) | `cargo relega`: `graph`, `codegen`, `api-check`, `style`, `lint`, `test` (включая `backends`), `tla`, `bench`, `doc`, `check` | Внутренние зависимости: `∅` |

<a id="bot-api-model-without-invalid-states"></a>

## Модель Telegram Bot API

Кодогенератор [`xtask/src/codegen.rs`](https://github.com/bondiano/relega/blob/main/xtask/src/codegen.rs) читает [`codegen/telegram/api.json`](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json) и соблюдает пять строгих правил:

1. **Константные теги никогда не попадают в поля структур.** Во всех 183 тегированных подтипах (`MessageOriginUser`, `ChatMemberOwner`, `InputMediaPhoto`, `RichTextBold` и других) константное поле-дискриминатор (`type`/`status`/`source`) убирается из структуры и переносится в [`TaggedVariant`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/src/primitives.rs). Поэтому сконструировать `ChatMemberOwner` со статусом `"kicked"` невозможно.
2. **Самостоятельное использование тегированных подтипов сохраняет тег.** Поля вроде `InputRichBlockPhoto.photo: InputMediaPhoto` автоматически получают `#[serde(with = "crate::codec::tagged")]`, так что `"type": "photo"` записывается ровно один раз при сериализации и проверяется при десериализации.
3. **Детерминированные кодеки вместо слепого `#[serde(untagged)]`.**
   - 26 стандартных объединений используют `#[serde(tag = "...")]`.
   - `MaybeInaccessibleMessage` различает варианты по официальному инварианту `date == 0`.
   - `RichText` выбирает ветку по типу JSON (`String`, `Array`, `Object["type"]`).
   - `InlineQueryResult` различает 7 пар кэшированных и некэшированных вариантов по полю `*_file_id`.
   - `InputMessageContent` диспетчеризует по уникальным обязательным ключам.
4. **Ацикличность проверяется во время кодогенерации.** Алгоритм Тарьяна находит рекурсивные циклы (`Message` ↔ `MaybeInaccessibleMessage`, `RichText` ↔ `RichText*`), точечно вставляет `Box<T>` и повторно проверяет граф, чтобы не осталось ни одного неразорванного цикла.
5. **Таблицы методов и обновлений работают по принципу fail-closed.** Любой новый метод в следующем релизе Bot API должен попасть в таблицу идемпотентности, иначе `cargo relega codegen` остановится с именем метода. Все 29 полей `Update` компилируются в `#[non_exhaustive] pub enum UpdateKind`.

## Контракт клиента

[Генератор запросов](https://github.com/bondiano/relega/blob/main/xtask/src/codegen/requests.rs) читает `fields` и `returns` каждого метода. Каждый тип запроса определяет `Request::METHOD` и `Request::Output`. Обязательные поля идут в конструктор, а необязательные получают builder-методы с именами параметров. Эфемерные ответы дополнительно получают второй конструктор `for_callback`. Ограничения на комбинации полей, описанные только текстом в спецификации, проверяются [отдельно](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/validate.rs) до отправки.

`Client<T>` вызывает `Transport::post_json` или передаёт поля и файлы в `Transport::post_multipart`. Транспорт владеет HTTP и токеном бота. [Проверка контракта](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/contract.rs) разбирает спецификацию независимо от генератора. [Разбор входящих событий](https://github.com/bondiano/relega/blob/main/xtask/src/codegen/updates.rs) возвращает заимствованное представление полезной нагрузки `Update`, сохраняя неизвестные поля и оставляя выбор сессии и обработчика фреймворку.

## HTTP и рантайм

**Фасад Telegram по умолчанию использует `reqwest` на Tokio-рантайме приложения.** На уровне плагина достаточно ограничения вроде `A: Execute<SendMessage>`. При сборке приложения Rust подставляет конкретный тип `A`: сетевой клиент использует `Client<ReqwestTransport>`, модульные тесты могут передать [мок на один метод](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/client.rs), а проверки сериализации работают с [`Client<Mock>`](https://github.com/bondiano/relega/blob/main/crates/testing/src/mock.rs). На этих границах нет `dyn`, `BoxFuture` или параметра типа рантайма.

| Сценарий | Зависимость приложения | Что выполняет запрос |
| --- | --- | --- |
| Бот на long polling | `relega` с дефолтными фичами и `features = ["tokio"]` | `relega::telegram(token)?` и `relega::runtime::Polling` на Tokio-рантайме приложения |
| Свой источник обновлений с акторами | `relega-tokio` или фасад с `default-features = false, features = ["tokio"]` | `Polling::from_updates(api, actors, retry)` использует `Execute<GetUpdates>` и переданный классификатор повторов на подготовленном эндпоинте |
| Синхронное приложение | `relega-telegram-ureq` или фасад с `default-features = false, features = ["ureq"]` | `telegram_sync(token)?.execute_sync(GetMe::new())?` в вызывающем потоке |
| Отдельная задача без бота | `relega-telegram-reqwest` | Тот же [адаптер](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/examples/send_message.rs) без `relega-core` |
| Свой HTTP-клиент или исполнитель | `relega-telegram-client` или `relega` с `default-features = false` | `Client::new(my_transport)`; ввод-вывод задаёт ваш `Transport` |
| [ESP32, ESP32-C3 и ESP32-C6](/relega/ru/docs/esp32/) | `relega` с `default-features = false`, `no_std` и `alloc` | Прошивка подключает аллокатор, HTTPS-транспорт и исполнитель для [асинхронного бота](https://github.com/bondiano/relega/blob/main/examples/esp32.rs) |
| Оффлайн-сценарий | `relega-testing` | События подаются напрямую актору; исходящие запросы пишутся в журнал |
| Сеть с управляемыми сбоями | `relega-cluster` | `sim::Network` управляет доставкой пакетов, записью на диск и виртуальным временем |

Выбор по умолчанию закреплён в фасаде. [Cargo объединяет фичи](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification): если хотя бы одна зависимость включает дефолтные фичи крейта, их отключение в другой зависимости не уберёт адаптер из сборки. Поэтому переносимые плагины зависят напрямую от `relega-telegram-client` или `relega-core`, у которых вообще нет HTTP-фичи. [Проверка графа](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) разрешает и проверяет зависимости этих крейтов и минимального фасада по отдельности.

### Насколько клиент зависит от рантайма

В [Frankenstein 0.54.0](https://github.com/ayrat555/frankenstein/blob/c9453393148606e022346fa789064978a9ad5bac/Cargo.toml#L20-L48) дефолтные фичи открывают только типы без HTTP. Фичи `trait-sync` и `trait-async` включают трейты для пользовательских транспортов, а встроенные адаптеры подключаются через `client-ureq` и `client-reqwest`. Его [асинхронный трейт](https://github.com/ayrat555/frankenstein/blob/c9453393148606e022346fa789064978a9ad5bac/src/trait_async.rs#L79-L87) использует `async-trait` и снимает ограничение `Send` под WASM.

В Relega [модели](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md), [клиент](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#choosing-an-execution-mode), транспорты и рантайм бота разнесены по отдельным крейтам. Все три режима клиента доступны без флагов фич: `execute_sync` выполняется в вызывающем потоке, `execute_local` допускает `Rc` и `!Send`-фьючерсы на любой платформе, а `Execute<R>` возвращает `impl Future + Send`. В [тестах независимости](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/independent.rs) все три режима используют общий код подготовки запроса и разбора ответа. Встроенные адаптеры покрывают `reqwest` и `ureq`; в браузере транспорт передаёт приложение. Запуск задач акторов требует `Send`.

### Почему выбраны эти транспорты

[Асинхронный reqwest](https://docs.rs/reqwest/0.13.5/reqwest/) даёт пул соединений и загрузку multipart. На нативных платформах ему нужен Tokio. Транспорт принимает [настройки HTTP-клиента](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/src/builder.rs), позволяя заранее настроить редиректы и повторы до сборки пула: например, при обрыве соединения во время `sendMessage` неизвестно, получил ли Telegram сообщение. Преобразование ошибок [вырезает URL](https://docs.rs/reqwest/0.13.5/reqwest/struct.Error.html) с токеном бота из диагностических сообщений. По умолчанию для TLS используется [native-tls](https://docs.rs/native-tls/latest/native_tls/), которому на Linux нужен OpenSSL.

[Синхронный ureq](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) блокирует вызывающий поток и не требует исполнителя. Оба клиента разделяют [общие правила](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) и [интеграционные проверки HTTP](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/tests/http.rs). Разбор альтернатив и компромиссов собран в [ADR по HTTP-транспортам](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/http-transports.md).

### Где нужен Tokio

Асинхронный клиент и обработчики возвращают стандартные фьючерсы. Актор обрабатывает одно событие через `receive`. Решение, когда опрашивать фьючерсы и какие задачи отменять при остановке, остаётся за приложением. HTTP-адаптер никогда не создаёт рантайм и не вызывает `block_on`. В [собранном вручную Tokio-рантайме](https://docs.rs/tokio/latest/tokio/runtime/struct.Builder.html#method.enable_all) должны быть включены таймеры и ввод-вывод.

В [реестре](https://github.com/bondiano/relega/blob/main/crates/tokio/src/registry.rs) Tokio управляет задачами акторов, ограниченными очередями, таймерами и отменой. В [поллинге](https://github.com/bondiano/relega/blob/main/crates/tokio/src/polling.rs) тот же рантайм прерывает активные запросы и ожидания противодавления при завершении работы. [Ключи сессий](https://github.com/bondiano/relega/blob/main/crates/core/src/session.rs) и переходы состояний тестируются без запуска задач. Обобщённый трейт `Runtime` навязал бы единые правила `spawn`, отмены, времени и каналов от одного рантайма.

## Выполнение Telegram-ботов

При включённой фиче `telegram` тип [`Bot<S, E, D>`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) по умолчанию работает с событиями `Update`, а `ChatActor<S>` задаёт псевдоним для `Actor<S, Update>`. Точка вызова Telegram в [`text_scene`](https://github.com/bondiano/relega/blob/main/src/telegram/text_scene.rs) находится в фасаде; клиент также можно вызывать из фоновых задач без ядра.

В [принятом ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/static-bot.md) подробно разобраны типы плагинов, семантика переходов и результаты бенчмарков. [Сквозной тест](https://github.com/bondiano/relega/blob/main/tests/scenes.rs) проверяет публичный API. [`Router`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs) реализует `Plugin`, как только группе маршрутов больше не требуются незакрытые проверки прав. Обычные функции-обработчики принимают событие, опциональное доказательство `Grant<G>` и извлечённые параметры. В [примере админки](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs) диспетчеризация зависит от активного шага, а гарды и middleware оборачивают всю группу целиком.

[Тестовые сценарии](https://github.com/bondiano/relega/blob/main/tests/dsl/conversation.rs) создают по одному `ChatActor` на ключ. `conversation()` и `Registry` используют общую настройку `session_key` и общее значение по умолчанию. [Сквозной тест](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/admission.rs) сравнивает изолированные и общие формы для участников группы. После каждого `receive` сценарий может проверять и состояние сессии, и новые вызовы `Client`.

Для выбора минимального набора проверок по любой подсистеме смотрите [карту проверок поведения](/relega/ru/docs/dx/#behavior) и [Руководство по тестированию](/relega/ru/docs/testing/).
