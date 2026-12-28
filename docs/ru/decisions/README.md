# Архитектурные решения Relega

[Обзор проекта](../../../README.md) · [Архитектура](../architecture.md) · [Сообщения](../messaging.md) · [Хранилище](../storage.md) · [Кластер](../cluster.md)

## Принятые решения

В каждом ADR описаны задача, выбранное решение, рассмотренные альтернативы и последствия. Ссылки на код и тесты показывают, где именно держится каждая гарантия.

| Решение | Что принято |
| --- | --- |
| [Кодогенерация Bot API](../../decisions/accepted/architecture/bot-api.md) | Единый контракт задаёт модели, параметры, результаты, классификацию методов и входящие события |
| [Автономный клиент](../../decisions/accepted/architecture/client.md) | `Execute<R>`, `execute_sync` и `execute_local` разделяют общую валидацию и декодирование ответов без зависимости от рантайма |
| [HTTP-адаптеры](../../decisions/accepted/architecture/http-transports.md) | Базовый reqwest, опциональный ureq, общие правила HTTP и независимые фичи |
| [Статические плагины и сцены](../../decisions/accepted/architecture/static-bot.md) | `Bot<S, E, D, M>` с настройками Telegram по умолчанию, статические группы маршрутов, доказательства прав и общие сцены |
| [Доменные команды](../../decisions/accepted/architecture/domain.md) | Адресуемые агрегаты отделяют чистые решения от локальных или симулируемых политик приёма и доставки |
| [Владение сессией](../../decisions/accepted/architecture/session-actors.md) | Один ключ задаёт и очередь, и состояние. Лимиты, вытеснение и остановка действуют в пределах одного реестра |
| [Long polling](../../decisions/accepted/architecture/polling.md) | Подтверждение принятого префикса пакета, поведение при перегрузке и ошибках, снятие вебхука и корректная остановка |
| [DSL тестирования](../../decisions/accepted/testing/conversation.md) | Сценарии используют ту же программу и выбор ключа, а ожидания привязаны к текущему ходу |
| [ESP32 и `no_std`](../../decisions/accepted/architecture/esp32.md) | Граница переносимой библиотеки и владение обработчиками на таргетах без атомарных указателей |
| [Ядро кластерного протокола](../../decisions/accepted/architecture/cluster-core.md) | Дизайн Sans-I/O и детерминированная симуляция сети. Физическое хранилище и реальный сетевой драйвер вынесены за эту гарантию |
| [Реконфигурация Joint Consensus и компакция](../../decisions/accepted/architecture/cluster-reconfig-compaction.md) | Двухкоммитный Joint Consensus (`Single -> Joint -> Single`), отдельная компакция журнала консенсуса с сохранением метаданных голосования, тикетов и эпох, а также аутентифицированный чанковый `InstallSnapshot` |

## Реализованные проектные спецификации (сохранены в `proposed/` ради стабильных ссылок)

| Спецификация | Охват | Статус кода и проверок |
| --- | --- | --- |
| [Надёжные ходы](../../decisions/proposed/architecture/durable-turns.md) | Надёжный приём, атомарное решение, outbox, неопределённые отправки и повтор | **Реализовано** на SQLite (`SqliteDurableHost`) и PostgreSQL 17 (`PostgresDurableHost`) с матрицами падений дочерних процессов ОС для приёма, завершения, статуса `Unknown` в outbox, возобновляемых потоков, расписаний и двухфазной компакции event sourcing; прогоны с отключением питания на физической флеш-памяти ESP32 остаются отдельно |
| [Распределённые чаты без лидера](../../decisions/proposed/architecture/distributed-chats.md) | Протокол узлов, кворумный приём, фенсинг владения и межпроцессная миграция | **Реализовано и формально проверено** в [`relega-cluster-net`](../../../crates/cluster-net/README.md) (голосующие по TCP+mTLS, `DiskReplicaStore` с `fsync`, размещение SWIM/HRW, живая передача владения, Joint Consensus `Reconfigure`, чанковый `InstallSnapshot`, внешняя доставка) и [`relega-cluster-telegram`](../../../crates/cluster-telegram/README.md); проверено через TLC (>105M состояний), 64-seed DST, BFS и линеаризуемость Jepsen |

Обе спецификации опираются на общую границу приёма. Прямой polling через `Registry` по-прежнему следует [правилам работы в памяти](../../decisions/accepted/architecture/polling.md), пока явно не настроен надёжный или кластерный приём.

## Отклонённые решения

[Первоначальный дизайн DSL](../../decisions/rejected/architecture/bot-dsl.md) сохраняет контекст Telega и дизайн со стиранием типов обработчиков. Его заменила [статическая композиция](../../decisions/accepted/architecture/static-bot.md).
