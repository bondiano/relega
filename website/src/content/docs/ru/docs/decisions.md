---
title: "Архитектурные решения Relega"
description: "В каждом ADR описаны задача, выбранное решение, рассмотренные альтернативы и последствия. Ссылки на код и тесты показывают, где именно держится каждая гарантия."
sidebar:
  label: "Архитектурные решения (ADR)"
---

## Принятые решения

В каждом ADR описаны задача, выбранное решение, рассмотренные альтернативы и последствия. Ссылки на код и тесты показывают, где именно держится каждая гарантия.

| Решение | Что принято |
| --- | --- |
| [Кодогенерация Bot API](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/bot-api.md) | Единый контракт задаёт модели, параметры, результаты, классификацию методов и входящие события |
| [Автономный клиент](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/client.md) | `Execute<R>`, `execute_sync` и `execute_local` разделяют общую валидацию и декодирование ответов без зависимости от рантайма |
| [HTTP-адаптеры](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/http-transports.md) | Базовый reqwest, опциональный ureq, общие правила HTTP и независимые фичи |
| [Статические плагины и сцены](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/static-bot.md) | `Bot<S, E, D, M>` с настройками Telegram по умолчанию, статические группы маршрутов, доказательства прав и общие сцены |
| [Доменные команды](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/domain.md) | Адресуемые агрегаты отделяют чистые решения от локальных или симулируемых политик приёма и доставки |
| [Владение сессией](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/session-actors.md) | Один ключ задаёт и очередь, и состояние. Лимиты, вытеснение и остановка действуют в пределах одного реестра |
| [Long polling](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/polling.md) | Подтверждение принятого префикса пакета, поведение при перегрузке и ошибках, снятие вебхука и корректная остановка |
| [DSL тестирования](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/testing/conversation.md) | Сценарии используют ту же программу и выбор ключа, а ожидания привязаны к текущему ходу |
| [ESP32 и `no_std`](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/esp32.md) | Граница переносимой библиотеки и владение обработчиками на таргетах без атомарных указателей |
| [Ядро кластерного протокола](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md) | Дизайн Sans-I/O и детерминированная симуляция сети. Физическое хранилище и реальный сетевой драйвер вынесены за эту гарантию |
| [Реконфигурация Joint Consensus и компакция](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-reconfig-compaction.md) | Двухкоммитный Joint Consensus (`Single -> Joint -> Single`), отдельная компакция журнала консенсуса с сохранением метаданных голосования, тикетов и эпох, а также аутентифицированный чанковый `InstallSnapshot` |
| [Надёжные каналы и агенты](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/durable-omni-agents-platform.md) | Омниканальные сессии, диалоги Discord, исполнение агентов, MCP и телеметрия |
| [Архитектура v0.3.0: устойчивость, мультимодальность, параллельные тулы, песочница, графы, открытые каналы и Deploy Kits](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/v030-resilience-multimodal-sandbox-graph-slack.md) | Конвейерный long polling (`PollingAckMode`), единая HTTP-устойчивость и `ModelRouter`, ссылочный мультимодальный `ChatMessage`, zero-dep `#[relega_tool]` и барьерный параллелизм, `relega-sandbox`, 2-фазные `SKILL.md`, `MemoryProvenance`, `relega_agent::graph`, открытый `ChannelId` с `relega-slack`, а также DNS-сиды кластера и Deploy Kits |
| [Реплицируемое хранилище v0.4.0](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/v040-bifrost-distributed-production.md) | Журнал Bifrost, `relega-cluster-store`, конвейерный Multi-Paxos и проверка отказов |

## Реализованные проектные спецификации (сохранены в `proposed/` ради стабильных ссылок)

| Спецификация | Охват | Статус кода и проверок |
| --- | --- | --- |
| [Надёжные ходы](https://github.com/bondiano/relega/blob/main/docs/decisions/proposed/architecture/durable-turns.md) | Надёжный приём, атомарное решение, outbox, неопределённые отправки и повтор | **Реализовано** на SQLite (`SqliteDurableHost`) и PostgreSQL 17 (`PostgresDurableHost`) с матрицами падений дочерних процессов ОС для приёма, завершения, статуса `Unknown` в outbox, возобновляемых потоков, расписаний и двухфазной компакции event sourcing; прогоны с отключением питания на физической флеш-памяти ESP32 остаются отдельно |
| [Распределённые чаты без лидера](https://github.com/bondiano/relega/blob/main/docs/decisions/proposed/architecture/distributed-chats.md) | Протокол узлов, кворумный приём, фенсинг владения и межпроцессная миграция | **Реализовано и формально проверено** в [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) (голосующие по TCP+mTLS, `DiskReplicaStore` с `fsync`, размещение SWIM/HRW, живая передача владения, Joint Consensus `Reconfigure`, чанковый `InstallSnapshot`, внешняя доставка) и [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md); проверено через TLC (>105M состояний), 256-seed DST, BFS и многопроцессные тесты линеаризуемости |

Обе спецификации опираются на общую границу приёма. Прямой polling через `Registry` по-прежнему следует [правилам работы в памяти](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/polling.md), пока явно не настроен надёжный или кластерный приём.

## Отклонённые решения

[Первоначальный дизайн DSL](https://github.com/bondiano/relega/blob/main/docs/decisions/rejected/architecture/bot-dsl.md) сохраняет контекст Telega и дизайн со стиранием типов обработчиков. Его заменила [статическая композиция](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/static-bot.md).
