# Полный родмап Relega: задачи, зависимости и критерии приёмки (AC)

> Единый сводный документ, собранный из [roadmap.md](roadmap.md) и всех 14 треков в [`docs/roadmap/`](roadmap/). Содержит полный перечень задач, пререквизитов, матриц отказов, критериев приёмки (AC), релизных майлстоунов Telegram и матрицы паритета с Telega (Gleam `f29d114`, v4.0.1).
>
> Связанные документы: [README](../README.md) · [Архитектура](architecture.md) · [Контракты сообщений](messaging.md) · [Реестр ADR](decisions/README.md) · [Инструменты разработки (DX)](dx.md) · [Сравнение Rust-библиотек](rust-telegram-bots.md)

## Содержание

1. [Цель, статусы и правило закрытия задач](#overview)
2. [Вехи фреймворка и архитектурные решения](#milestones)
3. [Порядок разработки и граф зависимостей](#priorities)
4. [Сводный индекс всех задач](#index)
5. [Кросс-канальная совместимость](#cross-channel)
6. [B0. Базовая проверяемая точка](#b0)
7. [Трек A. Агенты и канальные адаптеры (`A1`-`A5`)](#track-agents)
8. [Трек DM. Доменные команды, комнаты и доставка (`DM1`-`DM4`)](#track-domains)
9. [Трек MSG. Контракты сообщений и доставки (`MSG1`-`MSG5`)](#track-messaging)
10. [Трек R. Акторный рантайм и приём событий (`R1`-`R6`)](#track-runtime)
11. [Трек S. Хранилище, восстановление и фоновые задачи (`S1`-`S8`)](#track-storage)
12. [Трек Cluster. Выход кластера из симулятора на три машины](#track-cluster)
13. [Трек H. Встраиваемые устройства и ESP32 (`H0`-`H5`)](#track-esp32)
14. [Трек D. Сцены, персистентные флоу и диалоги (`D1`-`D5`)](#track-dialogs)
15. [Трек P. Плагины, события и ответы (`P1`-`P7`)](#track-plugins)
16. [Трек C. Клиент и покрытие Telegram Bot API (`C1`-`C7`)](#track-client)
17. [Трек E. Фичи экосистемы Telegram (`E1`-`E5`)](#track-ecosystem)
18. [Трек T. Тестовый DSL, стенды и критерии релиза (`T1`-`T4`)](#track-testing)
19. [Релизы Telegram (`M0`-`M5`) и проверка персистентности](#track-releases)
20. [Матрица паритета с Telega (Gleam `f29d114`)](#track-parity)
21. [Верификационные ворота и открытые вопросы](#gates)

---

<a id="overview"></a>

## 1. Цель, статусы и правило закрытия задач

**Цель фреймворка.** Запускать одни и те же типизированные прикладные решения в локальном акторе, на микроконтроллере и за реплицируемым инбоксом. Приложение владеет состоянием, событиями и ключами. Хост владеет порядком выполнения и восстановлением после сбоев. Каждый канал переводит входящие события в эти ключи и маршрутизирует ответы нужному получателю.

**Сквозная проверка (подтверждена для `MSG1`-`MSG3`/`MSG5`, `S1`-`S8`, `R1`-`R6`, `DM1`-`DM4`, `A1`-`A5`, `C1`-`C7`, `P1`-`P7`, `D1`-`D5`, `E1`-`E5`, `T1`-`T4`, `M0`-`M5`).** Два продюсера в комнате независимо шлют ID `1` (`MSG1`), потеря ответа с рестартом процесса возвращает сохранённую квитанцию без второго хода (`S7`/`MSG2`/`A4`/`A5`/`R4`), расписания и `/remind` разрешают гонки с отменой и переживают реальный OS-рестарт и живой `R6` handoff (`S4`/`MSG5`/`M3`), неоднозначная внешняя отправка остаётся видимой как `Unknown` отдельно от квитанции (`DM4`/`A5`/`E2`), ресторанный диалог (`M4`) восстанавливается посреди вложенной формы и подтверждения после реальных OS-крашей (`D2`-`D5`/`E3`/`T3`), персистентный `Flow` (`D2`) восстанавливается через PostgreSQL 17, Redis 7.4 и Valkey 8 (`S5.3` в CI), а все 11 примеров паритета и 5 внешних standalone-потребителей проходят офлайн (`M0`-`M5`, `T4`). Остались только внешние цели: live smoke test Discord (`A5.5`) и испытания на физической плате ESP32 (`H1`-`H5`).

### Обозначения статусов

| Статус | Значение |
| --- | --- |
| **Реализовано** | Описанный объём закрыт кодом и автотестами. |
| **Частично** | Часть контракта готова, в задаче явно перечислены недостающие проверки. |
| **Симулировано** | Протокол прошёл проверку под контролируемым виртуальным I/O; реальный диск, сеть и транспорт не проверены. |
| **Запланировано** | Целевой контракт; наброски API могут меняться при переносе в код. |

> Перед тем как опираться на любой майлстоун, сверяйся с [уровнями подтверждений](messaging.md#acknowledgments). Успешная кросс-компиляция ничего не доказывает о поведении при отключении питания. Симуляция сбоя проверяет протокол, но оставляет непроверенными файловую систему и транспорт.

### Правило закрытия задачи (Definition of Done)

1. Для каждого критерия приёмки (AC) прикрепить ссылку на код и тест, включая ветку ошибки.
2. Перенести устоявшийся контракт в документацию крейта (`README.md`, Rustdoc), заменив эскизы компилируемыми примерами.
3. Прогнать применимые проверки [T4](#t4).
4. Для изменений Telegram-адаптера обновить [матрицу паритета](#track-parity).
5. Майлстоун закрывается прохождением своего сквозного (end-to-end) сценария.

---

<a id="milestones"></a>

## 2. Вехи фреймворка и архитектурные решения

### Матрица готовности возможностей

| Возможность | Подтверждено сейчас | Что осталось доказать |
| --- | --- | --- |
| [Агенты и каналы](#track-agents) | **Реализовано (`A1`-`A4`); `A5` частично.** Типизированные события, очереди по ключам, Telegram-регистрация, WebSocket-демо (`A2`), авторизованные комнаты с ботом (`A3`), восстановление через SQLite + живой кластер (`A4`) и автономный Discord-адаптер (`A5`) на фикстурах без зависимостей Telegram. | Прогнать опциональный live smoke test (`ac_a5_5_live_discord_smoke`) с реальным `DISCORD_BOT_TOKEN` перед объявлением live-точек входа. |
| [Адресуемые домены](#track-domains) | **Реализовано (`DM1`-`DM2`, `DM4`; `DM3` симулировано с компакцией и `Command::PruneReceipts` из `S8.5`).** Чистый агрегат комнаты, скоупы квитанций сущностей, явная компакция лога и прунинг квитанций, внешняя доставка через два шлюза с `Unknown`-сверкой. | Подобрать бюджеты автоматического прунинга до запуска голосующей реплики на хосте с жёсткими лимитами памяти. |
| [Сообщения и доставка](#track-messaging) | **Реализовано (`MSG1`-`MSG3`, `MSG5`); `MSG4` частично.** Мульти-продюсерный `MessageHost`, долговечный SQLite/PostgreSQL intake/outbox + polling/вебхук (`R4`)/браузер (`A4`), возобновляемые потоки фактов с gap-ресинхронизацией, долговечные расписания и воркфлоу (`MSG5`), сертифицированные профили HTTP/WS, CBOR (`RLCB`), TCP+mTLS и хост-сертифицированный MQTT 5 QoS 1. | Сертифицировать профиль MQTT 5 QoS 1 на физической плате ESP32 (`H5`). |
| [Персистентность](#track-storage) | **Реализовано (`S1`-`S8`).** Версионированные снапшоты с фенсингом, SQLite WAL + `synchronous=FULL` двухтранзакционный intake/commit с реальными краш-тестами, фоновые задачи (`S4`, [`examples/group`](../examples/group/README.md)), PostgreSQL 17 (KV + `PostgresDurableHost` с краш-матрицей `S7`/`S8.3` + `D2` Flow) + Redis 7.4 + Valkey 8 (`S5` в CI `backends`), опциональный event sourcing и двухфазная компакция (`S8`), а также реплицируемый журнал партиций с компакцией (`S6`/`S8.5`). | Испытания обрыва питания flash на физических платах ESP32 (`H4`-`H5`). |
| [ESP32](#track-esp32) | **Кросс-собирается (`H0`); `H4`-`H5` частично на хосте (`relega-device`); `H1`-`H3` запланировано.** Переносимая комната, CBOR (`relega-core`), `#![no_std]` `FlashStore` + MQTT 5 QoS 1 (`relega-device`), кластерное ядро и Telegram-пример собираются под ESP32-C3, ESP32-C6 и Classic ESP32 (Xtensa) в CI. | Выполнить прогоны на физических платах (`H1`-`H5`), замерить память на железе и отрубить питание на ожидающей команде до заявлений о восстановлении с flash. |
| [Распределение](#track-cluster) | **Реализовано и формально верифицировано (`S6`, `R5`, `R6`, `DM4`, `S8.5`, `Reconfigure`, Telegram-ингресс, авто-миграция, TLA+/DST/Linearizability).** Живые процессы по TCP+mTLS на реальных дисках (`relega-cluster-net`), SWIM/HRW, Joint Consensus `Reconfigure` (`3->3`/`3->5`/`5->3`), компакция консенсус-лога с аутентифицированным чанкованным `InstallSnapshot`, кластерные Telegram Webhook/Polling (`relega-cluster-telegram`), опциональный `AutoMigrationController`, замеры `cargo relega bench`, TLC (>105M состояний), 64-seed DST, BFS model checker и Jepsen Wing–Gong linearizability. | Держать авто-миграцию выключенной по умолчанию до калибровки порогов под конкретный боевой профиль нагрузки. |
| [Воркфлоу и диалоги](#track-dialogs) | **Реализовано (`D1`-`D5`, `E3`, `T3`, `M4`, `S5.3`).** Неблокирующие короткие `wait`-матчеры, miss policy, `ChoicePrompt`, одноадресные таймеры Tokio и `#[scene(name)]` + `impl_scene!` (`D1`), персистентный `Flow` + `DurableFlowDriver` + гонки `MSG5` + восстановление на PostgreSQL/Redis/Valkey (`D2`/`S5.3`), мультифлоу-реестр, композиция, subflow и fork/join (`D3`), движок живого сообщения `Dialog` с обязательной ревизией `@<rev>` (`D4`), 9 видов виджетов, двухуровневые субдиалоги (`D5`), макрос `dialog!` и `BotCommands`, `relega-i18n` (`E3`), `DialogDriver`/DOT+Mermaid/56 базовых + 8 ресторанных `insta`-снапшотов (`T3`) и полный 8-шаговый ресторан `06` ([`examples/restaurant`](../examples/restaurant/README.md)) с OS-крашами в шаге 4 и шагах 6-7. | На хосте и в кластере задач не осталось. |
| [Плагины и экосистема Telegram](#track-plugins) | **Реализовано (`C1`-`C7`, `P1`-`P7`, `E1`-`E5`, `T1`-`T4`, `M0`-`M5`).** Клиент Bot API 10.5 с `reqwest`/`ureq` и очередью/рассылкой, все 29 обновлений, роутер и `impl_scene!` DSL, middleware/rate-limit/roles, автопубликация команд и статический вывод `allowed_updates` на Polling и Webhook (`R4`), `RichText`/streaming + `AC-P5.5` logged effects, клавиатуры/кодек/клики по меткам, альбомы (включая `S7` logged mode) и `ChatActionGuard`, групповой бот `08` ([`examples/group`](../examples/group/README.md)), вебхук `09` ([`examples/webhook`](../examples/webhook/README.md)), Deep Links + Inline (`E1`), Stars/платежи/платные медиа в [`examples/store`](../examples/store/README.md) (`E2`), локализация `relega-i18n` (`E3`), Mini Apps `relega-webapp` (`E4`), реакции и сьюта Bot API 10.4 (`E5`), 5 внешних standalone-сборок и [гайд эксплуатации](operations.md) (`T4`). | Опциональные живые прогоны к Bot API выполняются отдельно от офлайн-сьюты. |

### Архитектурные решения (ADR)

| Область | Принято и реализовано | Открытые расширения и операционные ворота |
| --- | --- | --- |
| Программа | [Статические плагины и сцены](decisions/accepted/architecture/static-bot.md), [доменные решения](decisions/accepted/architecture/domain.md), [переносимое ядро (`no_std`)](decisions/accepted/architecture/esp32.md), [мульти-продюсерные операции (`MSG1`)](#msg1) | Аппаратные прогоны на платах ESP32 (`H1`-`H5`) |
| Локальный хост | [Один владелец на активный ключ](decisions/accepted/architecture/session-actors.md), [поллинг](decisions/accepted/architecture/polling.md), [долговечный приём и завершение ходов (`S7`/`MSG2`/`MSG3`/`MSG5`/`S8`)](decisions/proposed/architecture/durable-turns.md) на SQLite и PostgreSQL, `S5.3` в CI и пример `08-group-bot` (`M3`) | На хосте открытых ворот нет |
| Репликация | [Sans-I/O протокол и симулятор](decisions/accepted/architecture/cluster-core.md), [Joint Consensus `Reconfigure` и компакция](decisions/accepted/architecture/cluster-reconfig-compaction.md), [живой TCP+mTLS кластер (`S6`/`R5`/`R6`/`DM4`)](decisions/proposed/architecture/distributed-chats.md) | Калибровка порогов перед включением `AutoMigrationController` по умолчанию |
| Telegram | [Кодогенерация модели](decisions/accepted/architecture/bot-api.md), [автономный клиент](decisions/accepted/architecture/client.md), [HTTP-адаптеры](decisions/accepted/architecture/http-transports.md), [сценарный DSL](decisions/accepted/testing/conversation.md), `M0`-`M5`, `E1`-`E5`, `T1`-`T4`, [гайд эксплуатации](operations.md) | Опциональный live smoke test Discord (`A5.5`) и платы ESP32 (`H1`-`H5`) |

---

<a id="priorities"></a>

## 3. Порядок разработки и граф зависимостей

Ниже приведена последовательность сквозных проверок фреймворка и их текущий статус. На каждом шаге остаются рабочими [сборка без Telegram (`A1`)](#a1), [кросс-компиляция под ESP32 (`H0`)](#h0) и существующие точки входа Telegram. Этапы 1-4 и 6-7, а также все релизные вехи Telegram (`M0`-`M5`) реализованы и подтверждены на хосте и в кластере; открытыми остаются аппаратные прогоны этапа 5 на платах ESP32 (`H1`-`H5`) и опциональный live smoke test Discord (`A5.5`).

| Порядок | Статус | Задачи и зависимости | Доказательство для перехода дальше |
| --- | --- | --- | --- |
| 1. Сообщения | **Реализовано** | [`MSG1`](#msg1) поверх [`DM1`-`DM2`](#dm1) и [`A1`](#a1) | Различать `Tell`, `Ask`, `Query` и `Signal`. Два аутентифицированных продюсера безопасно используют один и тот же числовой ID. Таймаут не отменяет уже принятую команду. |
| 2. Персистентность | **Реализовано** | [`S1`](#s1) и [`S2`](#s2) (версионированные снапшоты), [`S3`](#s3) (резервации), [`S7`](#s7) (атомарный приём и завершение) | Продолжить [регистрацию](#registration) в новом процессе. Убить процесс ещё раз после приёма и восстановить поставленное в очередь подтверждение. Отклонить устаревших писателей. |
| 3. Надёжная доставка | **Реализовано** | [`MSG2`](#msg2), [`T2`](#t2) и SQLite outbox | Восстановить тот же ответ или отказ. Дедуплицировать повторный эффект на способном к этому получателе. Сохранить `Unknown` после неоднозначной неидемпотентной отправки. |
| 4. События | **Реализовано** | [`MSG3`](#msg3) (публикация и подписки), опционально [`S8`](#s8) (event sourcing) | Независимые читатели восстанавливаются по курсору. Отстающий читатель фиксирует разрыв (gap). Прогон чекпоинта и хвоста даёт исходное состояние без повторной отправки эффектов. |
| 5. Встраиваемая работа | **Частично на хосте** (плата открыта) | [`H1`-`H5`](#h1) и выбранные профили [`MSG4`](#msg4) | Работать офлайн, ограничивать записи во flash, пережить отключение питания и переподключиться по WebSocket или MQTT. Проверять подтверждения брокера и приложения раздельно. |
| 6. Распределение | **Реализовано** | [`S6`](#s6), [`R5`](#r5), [`R6`](#r6), [`DM4`](#dm4) и [`MSG4`](#msg4) | Меньшинство не может принимать работу. Новый владелец продолжает ту же последовательность и эффекты. Предыдущая эпоха не может зафиксировать или отбросить намерение. |
| 7. Воркфлоу | **Реализовано** | [`S4`](#s4), [`MSG5`](#msg5) и [`D2`](#d2) | Отыграть гонку между срабатыванием таймера и отменой. Продолжить [бронирование (`06`)](#restaurant) с нужного шага, включая явную компенсацию при сбое downstream-сервиса. |

### Граф зависимостей между вехами фреймворка и адаптеров

Стрелки отражают ключевые пререквизиты. Каждый [сетевой профиль (`MSG4`)](#msg4-profiles) сертифицируется со своим адаптером после спецификации общих форматов. Локальное хранилище и драйвер реплик развиваются независимо. Общий кодек сессий становится обязательным на этапе handoff. Опциональный replay (`S8`) не блокирует первую сохранённую форму.

```mermaid
flowchart TD
    Local["A1, R1, DM1-DM2 · локальные агенты"] --> MSG1["MSG1 · идентичность и операции"]
    Local --> S2["S1-S2 · хранилище и схема"]
    S2 --> S7["S7 · долговечные ходы (SQLite)"]
    Intake["R2, S3 · приём и резервации"] --> S7
    MSG1 --> MSG2["MSG2 · надёжная доставка"]
    S7 --> MSG2
    MSG2 --> MSG3["MSG3 · подписки и курсоры"]
    S7 --> S8["S8 · опциональный replay"]
    S2 --> Jobs["S4 · фоновые задачи"]
    Jobs --> MSG5["MSG5 · долговечные воркфлоу"]
    MSG2 --> MSG5
    MSG1 --> MSG4["MSG4 · форматы и фикстуры"]
    Local --> H1["H0-H1 · устройство офлайн"]
    H1 --> Device["H4-H5 · реконнект и flash"]
    MSG4 --> Device
    S6["S6 · реплицируемый журнал"] --> R5["R5 · P2P-сеть"]
    R5 --> R6["R6 · живой handoff"]
    S2 --> R6
    R5 --> DM4["DM4 · внешняя доставка"]
    Local --> A2["A2 · браузерное демо"]
    A2 --> A5["A5 · Discord"]
    A2 --> A4["A4 · восстановление Web"]
    S7 --> A4
    R6 --> A4
```

---

<a id="index"></a>

## 4. Сводный индекс всех задач

| ID | Название задачи | Статус | Майлстоун / этап | Пререквизиты | Трек |
| --- | --- | --- | --- | --- | --- |
| [`B0`](#b0) | Базовая проверяемая точка (автотесты без токена) | Реализовано | M0 | нет | База |
| [`A1`](#a1) | Типизированные события и один владелец состояния | Реализовано | Ядро | `B0` | [agents.md](roadmap/agents.md#a1) |
| [`A2`](#a2) | Браузерный агент на том же DSL (WebSocket) | Реализовано | Локальный пример | `A1` | [agents.md](roadmap/agents.md#a2) |
| [`A3`](#a3) | Авторизованные комнаты и боты-участники | Реализовано | Web / комнаты | `A2`, `R3` | [agents.md](roadmap/agents.md#a3) |
| [`A4`](#a4) | Восстановление за пределами живого соединения | Реализовано | Web recovery | `A2`, `S2`, `S7`, `MSG2`, `MSG3`, `R5`, `R6` | [agents.md](roadmap/agents.md#a4) |
| [`A5`](#a5) | Адаптер Discord | Частично | Новый канал | `A1`, `A2` | [agents.md](roadmap/agents.md#a5) |
| [`DM1`](#dm1) | Адресация комнаты независимо от владельца | Реализовано | Ядро | `B0` | [domains.md](roadmap/domains.md#dm1) |
| [`DM2`](#dm2) | Принятие решения по команде и применение факта | Реализовано | Локально | `DM1` | [domains.md](roadmap/domains.md#dm2) |
| [`DM3`](#dm3) | Репликация команд и подтверждение отложенных эффектов | Симулировано (`S8.5` компакция и `PruneReceipts` реализованы; живые диски в `DM4`/`S6`) | Симулятор | `DM1`, `DM2` | [domains.md](roadmap/domains.md#dm3) |
| [`DM4`](#dm4) | Внешняя доставка за пределы симулятора | Реализовано | Распределение | `DM3`, `S6`, `R5` | [domains.md](roadmap/domains.md#dm4) |
| [`MSG1`](#msg1) | Операции и идентичность продюсера | Реализовано | Этап 1 | `A1`, `DM1`, `DM2` | [messaging.md](roadmap/messaging.md#msg1) |
| [`MSG2`](#msg2) | Надёжные команды и внешняя доставка | Реализовано | Этап 3 / M3 | `MSG1`, `S2`, `S3`, `S7` | [messaging.md](roadmap/messaging.md#msg2) |
| [`MSG3`](#msg3) | Публикация, подписки и возобновление по курсору | Реализовано | Этап 4 | `MSG2` | [messaging.md](roadmap/messaging.md#msg3) |
| [`MSG4`](#msg4) | Совместимость транспортов и кодеков | Частично (JSON/WS, CBOR `RLCB`, TCP+mTLS, `MSG4.5` и host MQTT 5 готовы; осталась плата `H5`) | Этапы 5-6 | `MSG1` | [messaging.md](roadmap/messaging.md#msg4) |
| [`MSG5`](#msg5) | Долговечные расписания и воркфлоу | Реализовано | Этап 7 | `S4`, `MSG2` | [messaging.md](roadmap/messaging.md#msg5) |
| [`R1`](#r1) | Один владелец на активный ключ | Реализовано | M1b | `A1` (`P1` для Telegram) | [runtime.md](roadmap/runtime.md#r1) |
| [`R2`](#r2) | Запуск и long polling | Реализовано | M1b | `C1`, `C2`, `R1` | [runtime.md](roadmap/runtime.md#r2) |
| [`R3`](#r3) | Супервизия, наблюдаемость и graceful shutdown | Реализовано | M3 | `R1`, `R2` | [runtime.md](roadmap/runtime.md#r3) |
| [`R4`](#r4) | Вебхук и вызовы API в HTTP-ответе | Реализовано (включая авто-`P4` и публикацию команд) | M3 | `C2`, `C3`, `P4`, `R1`, `R3` | [runtime.md](roadmap/runtime.md#r4) |
| [`R5`](#r5) | Одноранговый кластер без лидера | Реализовано | Кластер 1 | `R1`, `S6` | [runtime.md](roadmap/runtime.md#r5) |
| [`R6`](#r6) | Живая миграция актора между машинами | Реализовано | Кластер 2 | `R5`, `S2` | [runtime.md](roadmap/runtime.md#r6) |
| [`S1`](#s1) | Единый контракт хранилища, in-memory и SQLite | Реализовано | M3 (старт с `B0`) | `B0` | [storage.md](roadmap/storage.md#s1) |
| [`S2`](#s2) | Версионирование сессий и общий `Store` | Реализовано | M3 | `S1`, `R1` | [storage.md](roadmap/storage.md#s2) |
| [`S3`](#s3) | Дедупликация, журнал ошибок и ручной replay | Реализовано | M3 | `S1`, `R1`, `P3` | [storage.md](roadmap/storage.md#s3) |
| [`S4`](#s4) | Одноразовые и периодические задачи (`jobs`) | Реализовано | M3 | `S1`, `S2`, `R1` | [storage.md](roadmap/storage.md#s4) |
| [`S5`](#s5) | PostgreSQL, Redis и совместимые серверы | Реализовано (PostgreSQL 17, Redis 7.4, Valkey 8, `D2` Flow + CI `backends`) | M5 | `S1` | [storage.md](roadmap/storage.md#s5) |
| [`S6`](#s6) | Реплицируемый журнал партиций на реальных дисках | Реализовано | Кластер 1 | `B0` | [storage.md](roadmap/storage.md#s6) |
| [`S7`](#s7) | Однопроцессный intake и восстановление на SQLite | Реализовано | Ранний M3 | `R2`, `S1`, `S2`, `S3` | [storage.md](roadmap/storage.md#s7) |
| [`S8`](#s8) | Опциональный event sourcing и безопасная компакция | Реализовано | Этап 4 | `DM2`, `S7` | [storage.md](roadmap/storage.md#s8) |
| [`H0`](#h0) | Хост-тесты и кросс-компиляция ESP32 | Реализовано | База ESP32 | `A1` | [esp32.md](roadmap/esp32.md#h0) |
| [`H1`](#h1) | Выполнение на плате без сети | Запланировано | ESP32 1 | `H0` | [esp32.md](roadmap/esp32.md#h1) |
| [`H2`](#h2) | HTTPS для запросов Bot API с платы | Запланировано | ESP32 2 | `H0` | [esp32.md](roadmap/esp32.md#h2) |
| [`H3`](#h3) | Команды Telegram и восстановление Wi-Fi на плате | Запланировано | ESP32 3 | `H1`, `H2` | [esp32.md](roadmap/esp32.md#h3) |
| [`H4`](#h4) | WebSocket-клиент на плате и flash-восстановление | Частично (`FlashStore` на хосте; плата `H4` открыта) | ESP32 4 | `H1` | [esp32.md](roadmap/esp32.md#h4) |
| [`H5`](#h5) | MQTT 5 QoS 1 и восстановление после разрыва | Частично (`MQTT 5` + `FlashStore` на хосте; плата `H5` открыта) | ESP32 5 | `H1`, [flash](#flash), `MSG4` | [esp32.md](roadmap/esp32.md#h5) |
| [`D1`](#d1) | Сцены и короткое ожидание события (`wait`) | Реализовано (`AC-D1.1`-`D1.5`, `#[scene(name)]` + `impl_scene!` DSL) | M2 | `A1`, `R1` (`P1`, `P2` для Telegram) | [dialogs.md](roadmap/dialogs.md#d1) |
| [`D2`](#d2) | Персистентный `Flow` | Реализовано (`relega-flow`, `#[derive(FlowStep)]`, `DurableFlowDriver`, `MSG5`, SQLite краш-матрица) | M4 | `S1`, `S2`, `P1` (`S3` для броней) | [dialogs.md](roadmap/dialogs.md#d2) |
| [`D3`](#d3) | Несколько флоу, композиция и навигация | Реализовано | M4 | `D2`, `P2`, `P6` | [dialogs.md](roadmap/dialogs.md#d3) |
| [`D4`](#d4) | Окна и одно живое сообщение (`Dialog`) | Реализовано | M4 | `D2`, `D3`, `P5`, `P6` | [dialogs.md](roadmap/dialogs.md#d4) |
| [`D5`](#d5) | Виджеты и вложенные диалоги | Реализовано | M4 | `D4` | [dialogs.md](roadmap/dialogs.md#d5) |
| [`P1`](#p1) | Все 29 типов обновлений и целевая адресация ответа | Реализовано | M1b | `C4` | [plugins.md](roadmap/plugins.md#p1) |
| [`P2`](#p2) | Роутер как обычный плагин | Реализовано | M2 | `P1` | [plugins.md](roadmap/plugins.md#p2) |
| [`P3`](#p3) | Общее middleware, данные обновления и права | Реализовано | M2 | `P2` (`R1` для раннего отказа) | [plugins.md](roadmap/plugins.md#p3) |
| [`P4`](#p4) | Метаданные команд и подписка `allowed_updates` | Реализовано | M2 | `P2`, `R2` | [plugins.md](roadmap/plugins.md#p4) |
| [`P5`](#p5) | Ответы, форматирование и стриминг текста | Реализовано | M2 | `C1`, `P1` | [plugins.md](roadmap/plugins.md#p5) |
| [`P6`](#p6) | Клавиатуры и типизированные колбэки | Реализовано | M2 | `P1`, `P3`, `C1` | [plugins.md](roadmap/plugins.md#p6) |
| [`P7`](#p7) | Альбомы (media groups) и действия в чате | Реализовано | M2 | `C3`, `P1`, `R1` | [plugins.md](roadmap/plugins.md#p7) |
| [`C1`](#c1) | Полная кодогенерация API из контракта | Реализовано | M1a | `B0` | [client.md](roadmap/client.md#c1) |
| [`C2`](#c2) | HTTP-адаптеры: `reqwest` и `ureq` | Реализовано | M1b | `C4` | [client.md](roadmap/client.md#c2) |
| [`C3`](#c3) | Файлы, загрузки (multipart) и скачивания | Реализовано | M2 | `C1`, `C2` | [client.md](roadmap/client.md#c3) |
| [`C4`](#c4) | Полнота покрытия всех 194 методов Bot API | Реализовано | M1a | `C1` | [client.md](roadmap/client.md#c4) |
| [`C5`](#c5) | Трансформеры, классификация ошибок и ретраи | Реализовано | M2 | `C1`, `C2` | [client.md](roadmap/client.md#c5) |
| [`C6`](#c6) | Очередь исходящих запросов и рассылка (`Broadcast`) | Реализовано | M3 | `C5` | [client.md](roadmap/client.md#c6) |
| [`C7`](#c7) | Поддержка актуальности Bot API (миграция 10.4 -> 10.5) | Реализовано | M1b | `C4`, `C2` | [client.md](roadmap/client.md#c7) |
| [`E1`](#e1) | Deep Links и Inline-режим | Реализовано | M5 | `P1`, `P4`, `C1` | [ecosystem.md](roadmap/ecosystem.md#e1) |
| [`E2`](#e2) | Платежи, Stars и платные медиа | Реализовано | M5 | `P1`, `P3`, `D1`, `S3` | [ecosystem.md](roadmap/ecosystem.md#e2) |
| [`E3`](#e3) | Локализация (`i18n`) | Реализовано | M4 | `P3` (`P4` для меню) | [ecosystem.md](roadmap/ecosystem.md#e3) |
| [`E4`](#e4) | Mini Apps и проверка доверенных данных | Реализовано | M5 | `C1`, `P1` | [ecosystem.md](roadmap/ecosystem.md#e4) |
| [`E5`](#e5) | Реакции, спецсобытия и Bot API 10.4 | Реализовано | M5 | `P1`, `P4`, `C4` | [ecosystem.md](roadmap/ecosystem.md#e5) |
| [`T1`](#t1) | Conversation DSL, изолированные хендлеры и вывод типов | Реализовано (включая `AC-T1.8` клики) | M1b / M2 | `B0` (`R2` для сети) | [testing.md](roadmap/testing.md#t1) |
| [`T2`](#t2) | Рантайм-стенд, виртуальные часы и fault-тесты | Реализовано на хосте/кластере (включая `08`, `C6`+`T2`, 100k scale, `backends` в CI; платы в `H1`-`H5`) | M3 (`rig` в M1b) | `R1`, `S1` | [testing.md](roadmap/testing.md#t2) |
| [`T3`](#t3) | Драйвер диалогов, снапшоты и графы | Реализовано (56 базовых + 8 ресторанных `insta`-снапшотов) | M4 | `D2`, первый экран `D4` | [testing.md](roadmap/testing.md#t3) |
| [`T4`](#t4) | Критерии релиза и сопровождение | Реализовано (11/11 ботов, 5 standalone consumers, README/license audit, `operations.md`, CI) | M5 (на каждом этапе) | Все треки | [testing.md](roadmap/testing.md#t4) |
| [`M0`](#m0) | Prototype (локальная маршрутизация, сцены, админка) | Реализовано | M0 | нет | [roadmap.md](roadmap.md#telegram) |
| [`M1a`](#m1a) | Generated API (194 метода, 997 полей, 29 обновлений) | Реализовано | M1a | `C1`, `C4` | [roadmap.md](roadmap.md#telegram) |
| [`M1b`](#m1b) | Echo 00 в тестах и внешнем процессе (Bot API 10.5) | Реализовано | M1b | `C2`, `C7`, `P1`, `R1`-`R2`, `T1`, часть `C5`/`T2` | [releases.md](roadmap/releases.md#m1b) |
| [`M2`](#m2) | Admin-модуль как подключаемый плагин | Реализовано | M2 | `C3`, `C5`, `P2`-`P7`, `D1`, `T1.8` | [releases.md](roadmap/releases.md#m2) |
| [`M3`](#m3) | Эксплуатация, сбои посреди хода и нагрузка | Реализовано (`08-group-bot`, `09-webhook`, `S1`-`S4`/`S7`, `#registration`, ботовой `C6`+`T2`, 100k scale) | M3 | `C6`, `R3`, `R4`, `S1`-`S4`, `S7`, `MSG2`, `T2` | [releases.md](roadmap/releases.md#m3) |
| [`M4`](#m4) | Бронирование ресторана переживает рестарт | Реализовано (ресторан `06`, 8/8 шагов с OS-крашами, 56+8 снапшотов) | M4 | `D2`-`D5`, `E3`, `T3` | [releases.md](roadmap/releases.md#m4) |
| [`M5`](#m5) | Магазин, крейты-компаньоны и паритет с Telega | Реализовано (`E1`-`E5`, `S5`+CI, `T3`, `T4`, 11/11 ботов, 5 standalone consumers, `operations.md`) | M5 | `S5`, `E1`-`E2`, `E4`-`E5`, `T3`, `T4` | [releases.md](roadmap/releases.md#m5) |

---

<a id="cross-channel"></a>

## 5. Кросс-канальная совместимость

Любое изменение в общем коде (`relega-core`, `relega-tokio`, `relega-cluster`, `examples/shared`) обязано проходить обе колонки проверки ниже.

| Общее поведение | Потребитель Telegram | Независимый потребитель (без Telegram) |
| --- | --- | --- |
| [`A1` Типизированные события](#a1) | Скомпилировать существующие примеры `Bot<S, E, D>`, `Plugin` и `ChatActor<S>` с их исходными сигнатурами. | Собрать `relega-core` и `relega-tokio` по отдельности с выключенными фичами по умолчанию (`--no-default-features`). |
| [`A2` Переходы диалога](#a2) | Прогнать [регистрацию](../tests/scenes.rs) через адаптер Telegram. | Прогнать ту же сцену через два WebSocket-диалога, переподключить один до подтверждения и проверить изоляцию. |
| [`DM1`-`DM3` Квитанции команд](#dm1) | Сохранять сквозные по боту `update_id`, включая повторы в тот же чат и конфликты между чатами. | Использовать одинаковый ID команды независимо в двух комнатах. Повтор в одной комнате не меняет счётчик. |
| [`R1` Владение очередью](#r1) | Повторить тест группового допуска с ключами по участнику и общим ключом чата. | Подать прикладное событие в ограниченный mailbox. Полная очередь возвращает отклонённое событие и не тормозит другие ключи. |

### Канальные и платформенные проверки

- **WebSocket.** Сохранять [`A2`](#a2) запускаемым без учётных записей. Авторизованные многопользовательские комнаты ([`A3`](#a3)) и полное восстановление через SQLite + живой кластер ([`A4`](#a4)) реализованы в [`examples/webrooms`](../examples/webrooms/README.md).
- **Telegram.** Все релизные вехи [`M0`](#m0)-[`M5`](#m5) реализованы и подтверждены офлайн на Bot API 10.5 (`11/11` ботов паритета `00`-`10`, `5/5` внешних standalone-потребителей на закреплённом Rust и MSRV `1.100.0`, `S5.3` PostgreSQL 17 / Redis 7.4 / Valkey 8 с `D2` Flow в CI и [гайд эксплуатации](operations.md)).
- **Discord.** [`A5`](#a5) реализован в [`examples/discord`](../examples/discord/README.md) без зависимостей Telegram (`cargo relega graph`), переиспользует `Profile::step`, проверяет ключи `(guild, channel, user)` / DM / shared channel, реконнект Gateway и долговечный outbox (`Unknown`); опциональный live smoke test ждёт запуска с `DISCORD_BOT_TOKEN` и `DISCORD_TEST_CHANNEL_ID`.
- **ESP32.** Режимы [Standalone, Edge и Remote](#esp32-roles) определяют владельца каждого решения. Целевую конфигурацию сервера и наблюдения устройства хранить раздельно. Голосующий узел кластера на плате не требуется. `relega-device` (`FlashStore` + MQTT 5 QoS 1) и CBOR (`relega-core`) проходят хост-тесты и кросс-компилируются под C3/C6/Xtensa; аппаратные испытания на платах (`H1`-`H5`) открыты.

---

<a id="b0"></a>

## 6. B0. Базовая проверяемая точка

**Статус:** Реализовано (`M0`) · **Зависимости:** нет · **Источник:** [roadmap.md#b0](roadmap.md#b0), [dx.md](dx.md#behavior)

Все команды ниже выполняются из корня репозитория и не требуют токена Telegram.

| Команда | Что проверяет | Граница доказательства |
| --- | --- | --- |
| `cargo relega test agents` | [Прикладные события](../crates/core/tests/agents.rs), [CBOR](../crates/core/tests/cbor_wire.rs), [устройство MQTT5/FlashStore](../crates/device/tests/mqtt5_and_cross_version.rs), [очереди](../crates/tokio/tests/events.rs), [комнату](../examples/room/), [браузер](../examples/webchat/), [комнаты и восстановление (`A3`/`A4`)](../examples/webrooms/), [Discord (`A5`)](../examples/discord/), симулятор и [Telegram-сцену](../tests/scenes.rs). | Автономные loopback/SQLite/fixture тесты без реальных токенов Telegram и Discord; тесты устройства идут на хосте. |
| `cargo relega test cluster` | [Сетевые сбои](../crates/cluster/tests/network.rs), [64-seed DST + BFS model checker](../crates/cluster/tests/dst_chaos.rs), [живой TCP+mTLS кластер `relega-cluster-net`, Reconfigure/Compaction и Jepsen linearizability](../crates/cluster-net/tests/distributed_verification.rs), [кластерный Telegram-ингресс](../crates/cluster-telegram/tests/cluster_telegram.rs), [handoff чатов](../tests/distributed_chats/main.rs). | Loopback-процессы на локальном диске; TLA+/TLC запускается командой `cargo relega tla`. |
| `cargo relega test runtime` | [Поллинг и локальный HTTP](../crates/tokio/tests/poll_http.rs), [ключи](../crates/tokio/tests/session_keys.rs), [супервизию](../crates/tokio/tests/supervision.rs), [`D1` waits](../crates/tokio/tests/d1_waits.rs), [`P3`/`P4`/`P7` рантайм](../crates/tokio/tests/p3_p4_p7_runtime.rs) и [`C6` очередь/рассылку](../crates/tokio/tests/queue_broadcast.rs). | Локальные тесты `relega-tokio`; долговечные сьюты SQLite/Axum/Flow входят в `cargo relega check`. |
| `cargo relega test client` и `cargo relega test http` | [Типизированные запросы](../crates/client/README.md), [reqwest](../crates/reqwest/README.md) и [ureq](../crates/ureq/README.md): multipart, скачивания и ошибки. | Моки и loopback-серверы. Состояние [ретраев и рассылок](../crates/client/README.md#outbound) локально в процессе. |
| `cargo relega test testing` | [Админку](../examples/admin_feature/admin.rs), регистрацию, [P1-обновления](../tests/p1_updates.rs), [P2/P3 роутинг и middleware](../tests/p2_p3_routing_middleware.rs), [P5/P6 ответы и клавиатуры](../tests/p5_p6_replies_and_keyboards.rs), [E5 реакции и 10.4](../tests/e5_reactions_and_104.rs), [compile-fail](../tests/compile_fail.rs), [утверждения диалогов](../crates/testing/README.md), [стенд конкурентных владельцев](../crates/testing/tests/rig.rs) и [T3 56 снапшотов](../crates/testing/tests/t3_snapshots.rs). | Состояние и исходящие запросы проверяются в одном процессе. |
| `cargo relega test consumer` | [Автономный Echo 00](../tests/standalone/echo/) вне воркспейса на Bot API 10.5 с локальным HTTP-поллингом и остановкой по `SIGINT`. | Loopback Bot API сервер, без реального токена. |
| `cargo relega test backends` | [S5 PostgreSQL 17](../crates/postgres/tests/postgres_s5.rs) (`KV` + `PostgresDurableHost` с краш-матрицей `S7`/`S8.3`), [Redis 7.4 и отдельный Valkey 8](../crates/redis/tests/redis_s5.rs). | Требует Docker или `RELEGA_PG_URL`/`RELEGA_REDIS_URL`/`RELEGA_VALKEY_URL`; без тихих пропусков. |
| `cargo relega tla` и `cargo relega bench` | [Формальные спецификации TLC](../specs/tla/README.md) (>105M состояний) и release-замеры нагрузки/авто-миграции после `R6`. | Локальный JVM/TLC и loopback release-бенчмарк. |
| `cargo room-c3` и `cargo room-c6` | [Адаптер устройства](../examples/room/examples/device.rs) и переносимую комнату (плюс `relega-core` CBOR, `relega-device` и `relega-cluster` в CI). | Нужны целевые тулчейны; Xtensa и Telegram-сборки описаны в [`H0`](#h0). |
| `cargo relega check` | [Граф крейтов](../xtask/src/graph.rs), кодогенерацию, линтеры, изоляцию фич, тесты всего воркспейса (включая SQLite `S1`-`S4`/`S7`-`S8`/`R4`/`P5`/`P7`, `relega-axum`, `relega-flow`, `relega-i18n`, `relega-webapp`, `examples/restaurant`, `examples/store`, `examples/webhook`, `m2_examples_acceptance`) и строгий Rustdoc. | Кросс-сборки ESP32, внешние бэкенды, TLC и внешний потребитель проверяются отдельными командами. |

Для ручной проверки браузерного агента запускается `cargo run --locked -p relega-webchat` по сценарию из [`A2`](#a2). Базовый тест [админ-панели](../tests/dsl/conversation.rs) проверяет, что отказ второму пользователю не сбрасывает загрузку первого:

```rust
conversation()
    .as_user(1)
    .send("/media Summer")
    .expect_state(|s| matches!(s, Media::Upload { album, .. } if album == "Summer"))
    .as_user(2)
    .send("/media")
    .expect_reply("No media permissions")
    .as_user(1)
    .send_photo()
    .expect_reply("Photo saved")
    .run(admin_bot, Media::default);
```

---

<a id="track-agents"></a>

## 7. Трек A. Агенты и канальные адаптеры (`A1`-`A5`)

Источник: [docs/roadmap/agents.md](roadmap/agents.md) · Код: [relega-core](../crates/core/README.md), [relega-tokio](../crates/tokio/README.md), [examples/webchat](../examples/webchat/)

Агент с состоянием сохраняет идентичность между событиями. Пример [комнаты (`examples/room`)](../examples/room/src/lib.rs) считает визиты и хранит незавершённое подтверждение имени. WebSocket-адаптер заменяет соединение, пока актор сохраняет оба значения.

<a id="a1"></a>

### A1. Типизированные события и один владелец состояния

**Статус:** Реализовано (локально) · **Майлстоун:** Ядро · **Зависимости:** [`B0`](#b0) · **Код:** [`bot.rs`](../crates/core/src/bot.rs), [`agents.rs`](../crates/core/tests/agents.rs), [`registry.rs`](../crates/tokio/src/registry.rs), [`events.rs`](../crates/tokio/tests/events.rs)

Программа задаёт тип события `M`. `Actor<S, M>` обрабатывает по одному ходу за раз, без обязательного Tokio. `relega-tokio` добавляет ограниченную FIFO-очередь на активный ключ и глобальный лимит незавершённой работы. Для сборки без Telegram подключают `relega-core` и `relega-tokio` с `default-features = false`, явно указывая `M` в публичных сигнатурах (чтобы унификация фич Cargo не меняла сигнатуры).

| Аспект | Telegram | Web chat |
| --- | --- | --- |
| Событие | Сгенерированный `Update` | Прикладное событие с входящим текстом |
| Ключ | `by_chat_and_sender` по умолчанию, настраивается через `session_key` | ID диалога через `Registry::keyed` |
| Логика решения | [Общие правила регистрации](../examples/shared/profile.rs) | Те же правила `impl_scene!` |
| Ответ | `SendMessage`, адресованный по входящему сообщению | Текстовый фрейм в текущее соединение |

**Критерии приёмки (AC):**
- [x] **AC-A1.1 (Граф зависимостей и независимость ядра):** `cargo relega graph` и `cargo relega test agents` проходят. При раздельной проверке normal и build зависимостей каждого потребителя `relega-core` собирается без Tokio, а нейтральный рантайм и веб-пример собираются без типов и клиента Telegram.
- [x] **AC-A1.2 (Совместимость Telegram-сигнатур):** `cargo relega test runtime` и `cargo test --locked -p relega --test scenes --test dsl` проходят без изменения исходных сигнатур Telegram-плагинов, роутинга, поллинга и акторов.
- [x] **AC-A1.3 (Прикладное событие в `R1`):** Проверка [`R1`](#r1) с пользовательским событием: отклонённое при переполнении событие возвращается вызывающему, а для принятых ходов сохраняются порядок по ключу, изоляция ключей и прежнее состояние сессии при ошибке.

<a id="a2"></a>

### A2. Браузерный агент на том же DSL (WebSocket)

**Статус:** Реализовано (локальный пример) · **Майлстоун:** Локальный пример · **Зависимости:** [`A1`](#a1) · **Код:** [webchat README](../examples/webchat/README.md), [loopback tests](../examples/webchat/src/tests.rs), [`relega-room`](../examples/room/src/lib.rs)

`RoomBot` работает через трейт `TextFrame` одинаково на WebSocket-хосте и в [примере для устройства](../examples/room/examples/device.rs). Плагин ставит ответ в очередь до фиксации нового состояния, а соединение отправляет фрейм после завершения хода: актор может продвинуться вперёд, даже если клиент потерял ответ. Пример предназначен только для loopback (доверяет ID от клиента, автоповтора нет, выселение или остановка процесса сбрасывают RAM-состояние).

**Критерии приёмки (AC):**
- [x] **AC-A2.1 (Счётчик визитов и изоляция):** Два `/visit`, реконнект, затем ещё `/visit` продвигают счётчик с `2` до `3`. Кнопка **New chat** начинает отдельный счётчик с нуля до первого визита.
- [x] **AC-A2.2 (Независимая регистрация двух сессий):** Два разных session ID запускают `/name` и переходят на шаг ввода имени независимо.
- [x] **AC-A2.3 (Реконнект посреди подтверждения):** Ввод `Anya` в первом диалоге, ожидание промпта, клик **Reconnect** и отправка `yes` дают ответ `Done`, а повторный `/name` возвращает `Your name is Anya`.
- [x] **AC-A2.4 (Изоляция подтверждения и отмена):** Ввод другого имени во втором диалоге показывает в промпте только второе имя; отказ `no`, повторный ввод и `/cancel` выводят второй диалог из формы, не затрагивая сохранённое имя в первом.
- [x] **AC-A2.5 (Сетевые границы loopback):** Два сокета на одной сессии получают ответы в запрашивающий сокет; бинарные и слишком большие сообщения не доходят до актора; невалидный session ID и чужой `Origin` отклоняются до WebSocket upgrade.

<a id="a3"></a>

### A3. Авторизованные комнаты и боты-участники

**Статус:** Реализовано · **Майлстоун:** Web / комнаты · **Зависимости:** [`A2`](#a2), [`R3`](#r3) · **Код:** [`group.rs`](../examples/room/src/group.rs), [`group` tests](../examples/room/tests/group.rs), [`examples/webrooms`](../examples/webrooms/README.md), [`webrooms` tests](../examples/webrooms/src/tests.rs)

Расширение [адресуемой комнаты (`DM1`)](#dm1) до двух людей и одного бота в комнате. У комнаты собственный ключ `Address(1, room_id)` для состава участников, счётчика визитов и порядка сообщений; у приватного диалога бота с одним участником отдельный ключ `Address(2, (room_id, user_id))`.

**Критерии приёмки (AC):**
- [x] **AC-A3.1 (Аутентификация и отзыв доступа):** Каждое соединение аутентифицируется (`HttpOnly` cookie / `Bearer`), а доступ к комнате авторизуется до upgrade (`401`/`404`/`403`) и атомарно повторно проверяется в акторе комнаты при подписке. Отзыв членства при двух открытых вкладках закрывает обе (`Close 4003`), блокирует приватный диалог и отклоняет реконнект по скопированному ID комнаты (`403`) (`auth_and_revocation_terminate_both_tabs_and_block_reconnect_and_private_dialog`).
- [x] **AC-A3.2 (Общий порядок и изоляция бота):** Два участника шлют сообщения одновременно; все активные подписчики видят одинаковый непрерывный порядок `seq` в комнате. Ответ бота появляется один раз (`Author::Bot` структурно игнорируется + `DuplicateBotReply` guard) и не запускает бесконечный цикл. Приватная форма остаётся приватной (`concurrent_order_bot_single_reply_no_loop_and_private_form_isolation`).
- [x] **AC-A3.3 (Ограничение исходящих очередей и медленный читатель):** Исходящие очереди ограничены, задан per-frame write timeout. При паузе одного читателя остальные продолжают получать сообщения, отстающий отключается (`Close 4008`) с очисткой подписок, корректным реконнектом с `history_gap` и graceful shutdown (`Close 1001`, `/healthz` -> `503`) (`slow_reader_is_evicted_without_stalling_others_cleans_up_reconnects_and_shuts_down`).

<a id="a4"></a>

### A4. Восстановление за пределами живого соединения

**Статус:** Реализовано · **Майлстоун:** Web recovery · **Зависимости:** [`A2`](#a2), [`S2`](#s2), [`S7`](#s7), [`MSG2`](#msg2), [`MSG3`](#msg3), [`R5`](#r5), [`R6`](#r6) · **Код:** [`protocol.rs`](../examples/webrooms/src/protocol.rs), [`persistence.rs`](../examples/webrooms/src/persistence.rs), [`hub.rs`](../examples/webrooms/src/hub.rs), [`ws.rs`](../examples/webrooms/src/ws.rs), [`main.rs`](../examples/webrooms/src/main.rs), [`webrooms` tests](../examples/webrooms/src/tests.rs)

Восстановление состояния, повтор события, курсорная доставка и живой handoff проверены отдельными тестами в [`examples/webrooms/src/tests.rs`](../examples/webrooms/src/tests.rs) поверх протокола `v = 2`, `SqliteDurableHost` и `ClusterNode`.

**Критерии приёмки (AC):**
- [x] **AC-A4.1 (Восстановление состояния после рестарта):** Реальный OS-дочерний процесс начинает регистрацию, завершается, и новый процесс открывает ту же SQLite-БД (`RELEGA_WEBROOMS_DB`) и продолжает незавершённое имя по стабильному ключу и версионированному (`schema_version = 1`) состоянию без сохранения дескрипторов сокетов (`ac_a4_1_real_os_process_restart_restores_pending_name_without_persisting_sockets`).
- [x] **AC-A4.2 (Повторы после `S7` и `MSG2`):** Закрытие сокета после долговечного приёма и повторно после коммита с ретраем исходного `command_id` (включая >2^53 целочисленную строку) и payload: первый ретрай присоединяется к ожидающему ходу (`Accepted`), второй возвращает сохранённую квитанцию (`Committed`). Изменённый payload под тем же ID даёт `Conflict`. У другого диалога своя область ID (`ac_a4_2_retries_after_durable_admission_and_after_commit_conflict_and_isolated_scopes`).
- [x] **AC-A4.3 (Курсоры и пропуск истории с `MSG3`):** Переподключение с авторизованной подпиской и `last_cursor` доигрывает пропущенные события до переключения в live-режим. Потеря подтверждения курсора не приводит к дублям на клиенте. Курсор старше окна компакции выдаёт явный `gap` и ресинхронизацию. После отзыва членства ни replay, ни live не раскрывают приватные данные (`ac_a4_3_cursor_replay_before_live_dropped_ack_dedup_compaction_gap_and_revocation`).
- [x] **AC-A4.4 (Переживание handoff `R5`/`R6`):** Браузерная регистрация проходит через два шлюза и три живых TCP+mTLS голосующих узла (`ClusterNode`) в скоупе квитанций сущности ([`DM3`](#dm3)) через живой handoff с восстановлением очереди и отложенных эффектов; отключённый браузер запрашивает зафиксированные ответы по `GET /rooms/{room_id}/events?from_seq=N&scope=...` при наличии текущих прав (`ac_a4_4_browser_registration_survives_live_r5_r6_handoff_and_authorized_seq_fetch`).

<a id="a5"></a>

### A5. Адаптер Discord

**Статус:** Частично (фикстуры, ключи, реконнект, долговечный outbox и сборка без Telegram проверены; остался прогон live smoke с реальным токеном) · **Майлстоун:** Новый канал · **Зависимости:** [`A1`](#a1), [`A2`](#a2) · **Код:** [`examples/discord`](../examples/discord/README.md), [`key.rs`](../examples/discord/src/key.rs), [`events.rs`](../examples/discord/src/events.rs), [`sender.rs`](../examples/discord/src/sender.rs), [`adapter.rs`](../examples/discord/src/adapter.rs), [`discord` tests](../examples/discord/src/tests.rs)

Отдельный пример Discord (`relega-discord`) на том же `Profile::step` ([`examples/shared/profile.rs`](../examples/shared/profile.rs)), что Telegram и WebSocket. Приложение владеет Discord-клиентом (`twilight-gateway` + `twilight-http` + `twilight-model`); Gateway, interactions, учётные данные и доставка ответов остаются вне `relega-core` и реестра. Отслеживается независимо от [матрицы паритета Telega](#track-parity).

**Критерии приёмки (AC):**
- [x] **AC-A5.1 (Маппинг событий и контекста ответа):** Входящие `MESSAGE_CREATE` и `INTERACTION_CREATE` (slash `/name`, `/cancel` и кнопки `Yes`/`No`) преобразуются в типизированное событие `DiscordEvent`; в `Profile::step` передаётся только текстовый вход сцены, `ReplyTarget` (`ChannelMessage`, `InteractionCallback`, `ComponentUpdate`) остаётся в адаптере, сообщения от ботов игнорируются (`ac_a5_1_maps_message_and_interaction_fixtures_preserving_reply_target`).
- [x] **AC-A5.2 (Ключи сессий):** `Registry::keyed` использует `GuildMember(guild, channel, user)` по умолчанию, отдельное пространство имён `DirectMessage(channel, user)` для DM и явный режим `SharedChannel(guild, channel)`. Проверены два пользователя в одном канале, один пользователь в двух каналах и разделение guild/DM (`ac_a5_2_session_key_isolation_guild_dm_and_shared_channel`).
- [x] **AC-A5.3 (Сценарий на локальных фикстурах):** Старт (`/name`), пустой ввод, ввод имени (`Anya`), отказ (`No`), исправление (`Boris`), подтверждение (`Yes`) и `/cancel` проверены на JSON-фикстурах `twilight-model`, совпадают по решениям с [Telegram](../tests/scenes.rs) и [WebSocket](../examples/webchat/src/tests.rs), проверяют исходный `ReplyTarget` на каждом шаге и переживают реконнект Gateway при живом акторе (`ac_a5_3_registration_scenario_matches_telegram_and_webchat_across_gateway_reconnect`).
- [x] **AC-A5.4 (Долговечный адаптер):** На базе `SqliteDurableHost` (`S7`/`MSG2`) повтор исходного `event_id` после реконнекта/перезапуска возвращает записанный исход команды без второго хода (а изменённый payload даёт `Conflict`); потеря HTTP-ответа после удалённой доставки оставляет эффект `EffectStatus::Unknown` видимым отдельно от зафиксированной квитанции команды и блокирует автоматические дубли (`BlockedByUnknown`) до явной авторизованной сверки (`ac_a5_4_durable_replay_and_lost_remote_send_unknown_visibility`).
- [ ] **AC-A5.5 (Изоляция сборки и live smoke):** Изоляция сборки без зависимостей Telegram подтверждена (`cargo relega graph` `Build::Discord` и `cargo check -p relega-discord --no-default-features`). Опциональный live smoke test (`ac_a5_5_live_discord_smoke`, `#[ignore]`) реализован и ждёт прогона с реальными `DISCORD_BOT_TOKEN` и `DISCORD_TEST_CHANNEL_ID` перед объявлением поддерживаемых live-точек входа.

---

<a id="track-domains"></a>

## 8. Трек DM. Доменные команды, комнаты и доставка (`DM1`-`DM4`)

Источник: [docs/roadmap/domains.md](roadmap/domains.md) · Код: [`domain.rs`](../crates/core/src/domain.rs), [`examples/room`](../examples/room/src/lib.rs), [`chat.rs`](../crates/cluster/src/chat.rs)

Каждый `/visit` это явная команда; открытие или переподключение сокета не меняет счётчик.

<a id="dm1"></a>

### DM1. Адресация комнаты независимо от владельца

**Статус:** Реализовано (в ядре) · **Майлстоун:** Ядро · **Зависимости:** [`B0`](#b0) · **Код:** [`crates/core/src/domain.rs`](../crates/core/src/domain.rs)

`Address<K>` содержит `u64`-пространство имён и прикладной ключ; адрес не меняется при закрытии сокета или переносе владения. `Envelope<K, T>` несёт адрес, `i64` ID команды и типизированный вход. На встраиваемом устройстве сущность можно вызывать напрямую без сети и контрольной плоскости.

**Критерии приёмки (AC):**
- [x] **AC-DM1.1 (Независимость адресов):** Один и тот же ID в двух пространствах имён и два разных ID в одном пространстве ведут раздельные счётчики. Повтор команды на неверный адрес не меняет исходное состояние. Worker ID, дескриптор сокета и адрес очереди не используются как идентичность комнаты.
- [x] **AC-DM1.2 (Следующий шаг идентичности -> [`MSG1`](#msg1)):** Два устройства могут отправить команду `1` в одну комнату на одном акторе с сохранением независимых продюсеров при ретраях; перезапуск не переиспользует ту же идентичность для другой операции (`crates/core/src/messaging.rs`, `ac_msg1_1_and_dm1_2_independent_producers_reuse_id_1_and_detect_conflicts`).

<a id="dm2"></a>

### DM2. Принятие решения по команде и применение факта

**Статус:** Реализовано (локально) · **Майлстоун:** Локально · **Зависимости:** [`DM1`](#dm1) · **Код:** [`examples/room/tests/portable.rs`](../examples/room/tests/portable.rs)

`Aggregate` разделяет `decide` (возвращает факт или типизированный отказ) и `evolve` (применяет факт к состоянию) без зависимости от Telegram, браузера или Tokio. `Entity<K, A>` держит в RAM один ожидающий факт и последнюю квитанцию (теряются при уничтожении сущности). Сцена ([`D1`](#d1)) и доменная команда независимы: `/visit` в вебе не сбрасывает ожидание подтверждения имени.

**Критерии приёмки (AC):**
- [x] **AC-DM2.1 (Чистое решение и отказы):** `Visit(3)` с ID `42` в новой комнате даёт `Visited { total: 3 }`; группа размера `0` даёт `Refusal::EmptyGroup`; переполнение даёт `Refusal::Full`. Отказ не меняет счётчик и не испускает факт.
- [x] **AC-DM2.2 (Локальная квитанция и слот ожидания):** Новые ID строго растут внутри сущности. Идентичный повтор последнего ID возвращает `Duplicate` или кэшированный отказ; смена payload под тем же ID даёт `Conflict`; более старый ID даёт `Stale`. Пока факт не подтверждён, новая команда сразу возвращает `Pending` и проходит только после `acknowledge` для точного адреса и ID.
- [x] **AC-DM2.3 (Совместимость со сценой):** Выполнение `/visit` в одном диалоге с формой регистрации оставляет незавершённое подтверждение имени нетронутым.

<a id="dm3"></a>

### DM3. Репликация команд и подтверждение отложенных эффектов

**Статус:** Симулировано · **Майлстоун:** Симулятор · **Зависимости:** [`DM1`](#dm1), [`DM2`](#dm2) · **Код:** [`chat.rs`](../crates/cluster/src/chat.rs), [`replication.rs`](../examples/room/tests/replication.rs)

Воркер исполняет доменный код; реплики применяют записанный результат без повторного запуска прикладной логики и отправки сообщений. По умолчанию партиция хранит Telegram-скоуп `(bot, update_id)`, а в режиме сущностей скоуп `(namespace, entity_id, command_id)`. В прототипе ретеншн квитанций не ограничен и кэш прикладного ответа не хранится.

**Критерии приёмки (AC):**
- [x] **AC-DM3.1 (Выбор партиции, симуляция):** `Network::for_entities`, `Machine::for_entities` и `Durable::for_entities` согласуют единый скоуп квитанций на всех репликах.
- [x] **AC-DM3.2 (Постановка в очередь, симуляция):** `ChatKey::entity(namespace, id)` и `Command::enqueue` позволяют двум комнатам начинать с ID `1`; повтор с тем же payload возвращает исходный `seq`, с другим payload отклоняется как конфликт.
- [x] **AC-DM3.3 (Коммит и подтверждение эффектов, симуляция):** `Finish` атомарно записывает снапшот, завершённый `seq` и упорядоченные намерения. `Command::Ack` снимает только первое ожидающее намерение по точному `seq` и индексу и только от текущего владельца; после handoff старый владелец или внеочередной `Ack` отклоняются.
- [x] **AC-DM3.4 (Репликация визитов, симуляция):** Визиты `3` и `2` с переносом комнаты между воркерами и рестартом симулированного голосующего сходятся к итогу `5` на всех репликах (`cargo relega test agents` и `cargo relega test cluster`).
- [x] **AC-DM3.5 (Бюджет и компакция лога и квитанций):** Реализованы и проверены в [`S8.5`](#s8) компакция консенсус-лога (`Event::Compact` / `PartitionSnapshot` / `InstallSnapshot`), детерминированный прунинг завершённых квитанций с защитой незавершённого инбокса (`Command::PruneReceipts`) и потолок числа записей в снапшоте (`MAX_SNAPSHOT_ENTRIES`) в [`crates/cluster/tests/reconfig_and_compaction.rs`](../crates/cluster/tests/reconfig_and_compaction.rs) и [`crates/cluster-net/tests/reconfig_and_compaction.rs`](../crates/cluster-net/tests/reconfig_and_compaction.rs). (Сам `DM3` описывает Sans-I/O симулятор; реальные диски и внешняя доставка проверены в [`DM4`](#dm4) и [`S6`](#s6); автоматическую политику бюджета памяти подбирают перед запуском голосующего на ограниченном хосте.)

<a id="dm4"></a>

### DM4. Внешняя доставка за пределы симулятора

**Статус:** Реализовано · **Майлстоун:** Распределение · **Зависимости:** [`DM3`](#dm3), [`S6`](#s6), [`R5`](#r5) · **Код:** [`delivery.rs`](../crates/cluster-net/src/delivery.rs), [`disk.rs`](../crates/cluster-net/src/disk.rs), [`dm4_external_delivery.rs`](../crates/cluster-net/tests/dm4_external_delivery.rs)

Разделение публикации фактов, outbox и подтверждений доставки на реальных дисках и процессах.

**Критерии приёмки (AC):**
- [x] **AC-DM4.1 (Сбои вокруг отправки на реальных дисках):** Падение процесса после коммита намерения и до отправки: новый воркер находит тот же ID намерения и payload. Обрыв подтверждения доставки оставляет очередь консистентной после рестарта (`dm4_external_delivery.rs`).
- [x] **AC-DM4.2 (Стабильный ID доставки через смену владельца):** Тестовый получатель фиксирует `DeliveryId(key, seq, index)`, который не меняется при смене владельца (`1 -> 2`). При потере ответа после приёма и смене владельца повтор выполняется только для дедуплицирующего получателя; для неоднозначного неидемпотентного вызова фиксируется `ClaimState::Unknown` с обязательной авторизованной сверкой (`reconcile_unknown`) до ручного переотправления.
- [x] **AC-DM4.3 (Два шлюза и три независимых процесса):** Два non-voting шлюза (`gw1`, `gw2`) маршрутизируют в 3 живых TCP+mTLS голосующих узла; переподключение через второй шлюз и повтор того же ID команды дают один зафиксированный визит, стабильный `seq` и ожидаемый ответ.
- [x] **AC-DM4.4 (Подписчики [`MSG3`](#msg3) и граница `EffectivelyOnce`):** Остановка потребителя SQLite-проекции после локального коммита и до подтверждения курсора оставляет проекцию идемпотентной, а незавершённый неидемпотентный внешний вызов переводится в `BlockedByUnknown`.

---

<a id="track-messaging"></a>

## 9. Трек MSG. Контракты сообщений и доставки (`MSG1`-`MSG5`)

Источник: [docs/roadmap/messaging.md](roadmap/messaging.md), [docs/messaging.md](messaging.md)

Названия операций, политик и статусов ниже описывают целевые протокольные контракты, а не текущие экспортируемые Rust-методы. На каждом этапе сохраняются текущий Telegram API, автономная работа без Telegram и сборки под ESP32 ([`H0`](#h0)). Транспорт реализует только заявленное подмножество.

### Справка по контрактам из `docs/messaging.md`

| Операция | Семантика и правило повтора |
| --- | --- |
| `Tell` | Возврат на запрошенной границе приёма; прикладной ответ не требуется; при неопределённом приёме повтор с тем же ID. |
| `Ask` | Связывает ответ или типизированный отказ с командой; таймаут завершает только ожидание, но не отменяет ход; результат забирается по ID. |
| `Query` | Чтение зафиксированного состояния у текущего владельца или явно устаревшего чтения; при заданной минимальной ревизии ждёт в пределах дедлайна или возвращает недоступность; никогда не мутирует состояние. |
| `Publish` | Присваивает факту стабильную позицию в потоке; публикация независима от прогресса подписчиков. |
| `Subscribe` | Продолжение с последней обработанной позиции для пары `(subscription, stream)`; явный gap, если ретеншн обогнал курсор. |
| `Signal` | Допускает потерю, склейку (coalescing) и истечение; устаревший сигнал никогда не создаёт долговечное бизнес-изменение. |
| `Schedule` | Сохраняет цель, команду и срок срабатывания; каждое срабатывание получает стабильный ID и идёт через обычный приём. |

| Политика / Статус | Значение |
| --- | --- |
| `BestEffort` | Без автоповтора и восстановления; ограниченная очередь может отбросить сигнал. |
| `AtLeastOnce` | Хранение и повтор до требуемого подтверждения в пределах ретеншна и лимита попыток; возможны дубли. |
| `EffectivelyOnce` | Повтор + стабильный ID + атомарное изменение + сохранённый исход: не более одного изменения в окне квитанции. |
| `Accepted` / `Committed` / `Rejected` / `Delivered` / `Unknown` | `Accepted`: хост принял вход на заявленном уровне. `Committed`: решение, состояние, ответ и намерения записаны вместе. `Rejected`: записан терминальный бизнес-отказ. `Delivered`: именованный получатель подтвердил один эффект. `Unknown`: отправка могла дойти, нужна сверка или идемпотентный повтор. |

<a id="msg1"></a>

### MSG1. Операции и идентичность продюсера

**Статус:** Реализовано · **Майлстоун:** Этап 1 · **Зависимости:** [`A1`](#a1), [`DM1`](#dm1), [`DM2`](#dm2) · **Код:** [`messaging.rs`](../crates/core/src/messaging.rs), [`messaging` tests](../crates/core/tests/messaging.rs)

Контракты операций (`Tell`, `Ask`, `Query`, `Publish`, `Subscribe`, `Signal`, `Schedule`), политик доставки, статусов подтверждений и мульти-продюсерный `MessageHost` реализованы в `relega-core` (`no_std + alloc`) без сети, брокера, аллокатора счётчиков и привязки к исполнителю.

**Критерии приёмки (AC):**
- [x] **AC-MSG1.1 (Независимые продюсеры):** Два продюсера отправляют команду `1` в одну комнату; засчитываются оба визита. Повтор одного под исходным ID возвращает сохранённый исход; изменение неизменяемого содержимого даёт конфликт. Вторая комната в другом пространстве имён остаётся независимой (`ac_msg1_1_and_dm1_2_independent_producers_reuse_id_1_and_detect_conflicts`).
- [x] **AC-MSG1.2 (Совместимость скоупов и защита от спуфинга):** `Envelope`, `Entity`, явная версионированная миграция `ReceiptScopeMigration`, отклонение спуфинга `AuthPrincipal`, неоднозначного апгрейда, исчерпания `ProducerCounter` и невалидных целей проверены (`ac_msg1_2_legacy_compatibility_explicit_migration_spoofing_and_exhaustion`).
- [x] **AC-MSG1.3 (`Tell` и `Ask`):** `Tell` сообщает заявленный `AdmissionLevel`; для `Ask` потеря ответа после успеха и после типизированного отказа разрешается через `status` и ретрай без второго хода; `correlation_id` и `causation_id` отделены от идентичности (`ac_msg1_3_tell_and_ask_lost_reply_recovery_for_success_and_rejection`).
- [x] **AC-MSG1.4 (`Query` и `Signal`):** `Query` не мутирует состояние и не публикует события, отклоняет недоступный `min_revision`, явно помечает `stale`; `SignalQueue` при перегрузке склеивает и отбрасывает без повтора устаревших сигналов (`ac_msg1_4_query_read_only_and_signal_coalescing_under_overload`).
- [x] **AC-MSG1.5 (Порядок и ретрай при полной очереди):** Сохраняются порядок приёма внутри адреса и независимость адресов; повтор существующей квитанции отрабатывает даже при полной очереди (`ac_msg1_5_order_isolation_and_retry_succeeds_even_when_inbox_is_full`).

<a id="msg2"></a>

### MSG2. Надёжные команды и внешняя доставка

**Статус:** Реализовано (memory/SQLite/PostgreSQL двухтранзакционный хост, outbox с `Unknown`, бэкофф, durable Telegram polling, [браузерное восстановление (`A4`)](#a4) и долговечный вебхук [`R4`](#r4)) · **Майлстоун:** Этап 3 / M3 · **Зависимости:** [`MSG1`](#msg1), [`S2`](#s2), [`S3`](#s3), [`S7`](#s7) · **Код:** [`durable.rs`](../crates/storage/src/durable.rs), [`sqlite/durable.rs`](../crates/sqlite/src/durable.rs), [`webhook.rs`](../crates/tokio/src/webhook.rs), [`crates/axum`](../crates/axum/src/lib.rs), [`examples/webrooms/src/persistence.rs`](../examples/webrooms/src/persistence.rs), [`durable_s7_msg2_msg3.rs`](../crates/sqlite/tests/durable_s7_msg2_msg3.rs), [`r4_webhook_durable.rs`](../crates/sqlite/tests/r4_webhook_durable.rs)

**Критерии приёмки (AC):**
- [x] **AC-MSG2.1 (Память против диска и отказ политик):** Одна команда прогоняется на `MemoryDurableHost` и `SqliteDurableHost`; `BestEffort` явно отклоняется из долговечного бэклога (`ac_msg2_1_memory_vs_disk_and_policy_rejection`).
- [x] **AC-MSG2.2 (Краши на границах коммитов):** Реальный OS-дочерний процесс с `abort()` по обе стороны `Admission` и `Completion`, повтор при полном инбоксе, отказ, смена эпохи (`ac_s7_rows_1_and_2_admission_crash_recovery_and_full_inbox_dedup`, `ac_s7_rows_3_and_4_completion_and_effect_claim_crash_recovery`).
- [x] **AC-MSG2.3 (Раздельные статусы и `Unknown`):** Раздельные `Accepted`/`Committed`/`Rejected`/`Delivered`/`Unknown`; дедуплицируемый получатель получает повтор с тем же `DurableEffectId` через handoff; неидемпотентная отправка при неопределённом исходе переходит в `Unknown`, блокирует зависимые отправки и требует авторизованной сверки (`ac_msg2_3_idempotent_redelivery_and_unknown_blocking`).
- [x] **AC-MSG2.4 (Попытки, бэкофф и безопасные логи):** Запись попыток, бэкофф, исчерпание бюджета изолирует только застрявший ключ, ручное восстановление проверяет права, диагностика ограничена без секретов (`ac_msg2_4_exhausted_key_isolates_siblings_and_manual_recovery_checks_auth`).
- [x] **AC-MSG2.5 (Перенос на адаптеры):** Долговечный [поллинг (`R2`)](#r2) (`ac_s7_4_polling_retains_ticket_44_past_gap_43_across_restart_until_offset_45`), [браузерный шлюз (`A4`)](#a4) (`ac_a4_2_retries_after_durable_admission_and_after_commit_conflict_and_isolated_scopes`) и [вебхук (`R4`)](#r4) (`ac_r4_5_and_ac_msg2_5_logged_mode_stalled_commit_crash_recovery_and_outbox` с реальными OS child-process крашами до и после коммита) проверены.

<a id="msg3"></a>

### MSG3. Публикация, подписки и возобновление

**Статус:** Реализовано · **Майлстоун:** Этап 4 · **Зависимости:** [`MSG2`](#msg2) · **Код:** [`durable.rs`](../crates/storage/src/durable.rs), [`sqlite/durable.rs`](../crates/sqlite/src/durable.rs), [`durable_s7_msg2_msg3.rs`](../crates/sqlite/tests/durable_s7_msg2_msg3.rs)

**Критерии приёмки (AC):**
- [x] **AC-MSG3.1 (Только зафиксированные факты):** Публикуются только зафиксированные версионированные факты со стабильными позициями; отклонённая команда сдвигает inbox `seq` без записи в поток (`ac_msg3_committed_facts_independent_consumers_prefix_ack_and_compaction_gap_resync`).
- [x] **AC-MSG3.2 (Два независимых подписчика):** Остановка первого подписчика после локальной проекции до подтверждения и повторная доставка с идемпотентной проекцией; второй подписчик сохраняет свой курсор (`ac_msg3_committed_facts_independent_consumers_prefix_ack_and_compaction_gap_resync`).
- [x] **AC-MSG3.3 (Backpressure и префиксное подтверждение):** Ограничен `max_in_flight`, внеочередной `ack` не перескакивает более ранний пропуск, реконнект сбрасывает in-flight (`ac_msg3_committed_facts_independent_consumers_prefix_ack_and_compaction_gap_resync`).
- [x] **AC-MSG3.4 (Компакция и gap catch-up):** Компакция возвращает явный `SubscriptionPoll::Gap` с `GapReport` и совместимым `StreamCheckpoint`, ресинхронизация догоняет хвост без пропусков и дублей (`ac_msg3_committed_facts_independent_consumers_prefix_ack_and_compaction_gap_resync`).

<a id="msg4"></a>

### MSG4. Совместимость транспортов и кодеков

**Статус:** Частично (сертифицированы JSON over HTTP/WS, Bounded CBOR `RLCB`, Peer TCP+mTLS и `AC-MSG4.5`; для MQTT 5 QoS 1 реализован и проверен `no_std` host-протокол и симуляция, ожидает аппаратный прогон `H5`) · **Майлстоун:** Этапы 5-6 · **Зависимости:** [`MSG1`](#msg1) · **Код:** [`crates/core/src/cbor.rs`](../crates/core/src/cbor.rs), [`crates/device`](../crates/device/src/lib.rs), [`wire.rs`](../crates/cluster-net/src/wire.rs), [`tls.rs`](../crates/cluster-net/src/tls.rs), [`webrooms/src/protocol.rs`](../examples/webrooms/src/protocol.rs)

Сначала задаются версионированные форматы, лимиты ресурсов и общие тестовые векторы (фикстуры), чтобы адаптеры могли развиваться независимо. Публичный протокол, протокол пиров, формат хранения и доменная схема эволюционируют раздельно. Прямые акторы и агрегаты продолжают работать без транспорта.

<a id="msg4-profiles"></a>

**Критерии сертификации профилей (каждый профиль сертифицируется независимо, когда готов его адаптер):**
- [x] **AC-MSG4.1 (Профиль JSON over HTTP и WebSocket):** Аутентификация продюсера (`HttpOnly` cookie / `Bearer`), ограничение размеров фреймов и сообщений, реконнект через два шлюза (`ac_a4_4`), точное сохранение больших >2^53 целочисленных строковых ID (`9007199254740993`), и гарантия, что ping, запись в сокет или HTTP upgrade не завершают команду (`examples/webrooms/src/{protocol,ws,tests}.rs`).
- [x] **AC-MSG4.2 (Профиль Bounded binary frames / CBOR):** `cbor4ii` (`MIT`, `#![no_std]` под feature `cbor` в `relega-core`) + 10-байтный заголовок `RLCB` с проверкой лимита до аллокации тела, канонический RFC 8949 §4.2.1 CBOR, диапазоны целых, лимиты вложенности, неизвестные версии, обрезанные фреймы и общие фикстуры для хоста (`crates/core/tests/cbor_wire.rs`), `examples/room/tests/cbor_device.rs` и кросс-сборки ESP32-C3/C6.
- [ ] **AC-MSG4.3 (Профиль MQTT 5 QoS 1):** `#![no_std]` Sans-I/O MQTT 5 QoS 1 + двухслотовый `FlashStore` (`crates/device`) и host-симуляция раздельной потери `PUBACK` / app-ack и power-cycle с сохранённым ID сертифицированы на хосте (`crates/device/tests/mqtt5_and_cross_version.rs`) и кросс-компилируются под ESP32-C3/C6; физический аппаратный прогон [`H5`](#h5) на плате ожидается.
- [x] **AC-MSG4.4 (Профиль Peer TCP с mTLS):** Отклонение чужих кластеров, неверных пиров/подмены сертификата и несовместимых версий; обработка разрезанных, склеенных, обрезанных и превышающих лимит фреймов до аллокации; разрыв соединения между долговечным голосом и его ответом; меньшинство не может принимать работу (`wire.rs`, `r5_r6_network_and_handoff.rs`, `s6_disk_and_quorum.rs`).
- [x] **AC-MSG4.5 (Межверсионная совместимость и валидация):** Backpressure, независимые ручные векторы по всем 4 профилям (`JSON v3` через живой WebSocket в `ac_msg4_5_json_v3_rejected_before_room_mutation`, `CBOR RLCB`, `MQTT 5`, `Peer TCP+mTLS RLNW`), аддитивная совместимость и fail-closed отклонение старших версий до мутации состояния, а также явные capability guards (`MSG2` для durable, `MSG3` для resumable streams) проверены (`crates/device/tests/mqtt5_and_cross_version.rs`, `examples/webrooms/src/tests.rs`).

<a id="msg5"></a>

### MSG5. Долговечные расписания и воркфлоу

**Статус:** Реализовано · **Майлстоун:** Этап 7 · **Зависимости:** [`S4`](#s4), [`MSG2`](#msg2) · **Код:** [`schedule.rs`](../crates/storage/src/schedule.rs), [`workflow.rs`](../crates/storage/src/workflow.rs), [`sqlite/durable.rs`](../crates/sqlite/src/durable.rs), [`s4_msg5_schedules.rs`](../crates/sqlite/tests/s4_msg5_schedules.rs), [`msg5_workflows_and_handoff.rs`](../crates/cluster-net/tests/msg5_workflows_and_handoff.rs)

Сработавшие задачи идут через обычный приём команд. Сохраняются именованные шаги и данные; ожидающий воркфлоу освобождает воркера и продолжает работу в новом процессе (более простой планировщик, сдвигающий расписание до исполнения, относится к [`S4`](#s4)).

**Критерии приёмки (AC):**
- [x] **AC-MSG5.1 (Гонка таймера и атомарный admit+advance):** Под виртуальными часами (`ManualClock`) проверена гонка отмены, замены (`generation`) и срабатывания; атомарный `admit + advance` в одной SQLite-транзакции с реальными child-process краш-тестами `BeforeScheduleAdmitCommit` / `AfterScheduleAdmitCommit` и дедупликацией по стабильному ID срабатывания (`ac_msg5_1_timer_race_atomic_admit_advance_and_real_crash_both_sides`).
- [x] **AC-MSG5.2 (Политики опозданий и пропущенных запусков):** Реализованы `MissedRunPolicy::{Skip, CoalesceOne, CatchUpBounded, ShiftFromCompletion}` и `LatePolicy::{FireImmediately, ExpireAfter}`; перезагрузка после 10 пропущенных интервалов без burst и сохранение неизвестного обработчика для совместимого деплоя проверены (`ac_msg5_2_late_missed_ten_intervals_without_burst_and_unknown_handler_preservation`).
- [x] **AC-MSG5.3 (Бронирование через двух владельцев и компенсация):** В двухвладельческой саге бронирования (`BookingCoordinator` + `TableInventory` + внешний уведомитель) проверены дедупликация подтверждений, корреляция ответов, освобождение воркера и продолжение в новом OS-процессе по `ScheduledCommandEnvelope.handler_name`, ретрай-таймаут -> `timed_out`, отдельная идемпотентная компенсация с сохранением исхода и видимость/сверка `Unknown` (`ac_msg5_3_two_owner_booking_dedup_timeout_and_idempotent_compensation`, `ac_msg5_3_unresolved_external_notification_remains_visible_and_reconcilable`).
- [x] **AC-MSG5.4 (Сравнение локального рестарта и handoff [`R6`](#r6)):** Один и тот же `WorkflowMachine` прогнан на `SqliteDurableHost` (локальные рестарты) и на живом 3-voter TCP+mTLS `ClusterNode` (`R6` handoff `n1 -> n2 -> n3`): идентичные именованные шаги, ожидающие ID команд, компенсации и терминальный результат (`ac_msg5_4_local_restart_and_live_r6_handoff_produce_identical_workflow_checkpoints`).

---

<a id="track-runtime"></a>

## 10. Трек R. Акторный рантайм и приём событий (`R1`-`R6`)

Источник: [docs/roadmap/runtime.md](roadmap/runtime.md) · ADR: [session-actors](decisions/accepted/architecture/session-actors.md), [polling](decisions/accepted/architecture/polling.md), [distributed-chats](decisions/proposed/architecture/distributed-chats.md)

`Registry::keyed(program, create, route)` и `Registry::keyed_with_loader(program, load, route)` выбирают владельца состояния до приёма события. Поллинг, офсеты и ключи Telegram живут за фичей `telegram`. Одна функция `app(api)` работает и в тестах с `MockClient`, и в сетевом адаптере.

<a id="r1"></a>

### R1. Один владелец на активный ключ

**Статус:** Реализовано (`M1b`) · **Майлстоун:** M1b · **Зависимости:** [`A1`](#a1), [`P1`](#p1) (для ключей Telegram) · **Код:** [`registry.rs`](../crates/tokio/src/registry.rs), [`actors.rs`](../crates/tokio/tests/actors.rs), [`admission.rs`](../crates/tokio/tests/admission.rs), [`rig.rs`](../crates/testing/tests/rig.rs)

**Единая функция выбора ключа:** одна функция задаёт ключ для очередей, сессий и тестов (и в дальнейшем для [`S2`](#s2) и [`R5`](#r5) с явным пространством имён). Реестр вычисляет ключ ровно один раз на входе; цель ответа определяется отдельно.

| Режим ключа | Проверяемое поведение |
| --- | --- |
| Web-диалог ([`A2`](#a2)) | Новый сокет с тем же ключом продолжает форму; другой ключ начинает новую. |
| Telegram по умолчанию `(chat, sender)` | В группе A и B ведут независимые имена; личный чат A с ботом также изолирован. |
| Общий чат (`by_chat`) | Два участника мутируют одну очередь в порядке поступления. |
| Пользователь (`by_user`) | Переход из группы в личку сохраняет одну сессию. |
| Пользовательский ключ | Форум делится по топикам; в общем хранилище в пространство имён входят ID бота и (если есть) business connection. |

**Критерии приёмки (AC):**
- [x] **AC-R1.1 (Однократная инициализация и защита преемника):** Два одновременных первых события на один ключ запускают одну инициализацию. Пока загрузка на паузе, остальные сессии отвечают. Завершение старого владельца после замены не удаляет запись преемника. Проверены чтение сессии по ключу, таймаут инициализации и отключаемое выселение по простою.
- [x] **AC-R1.2 (Очередь ёмкости 1 и независимость ключей):** Хендлер `A1` стоит на барьере, `A2` принят, `A3` возвращён с исходным событием и признаком переполнения. При свободной глобальной квоте `B1` завершается до снятия барьера; далее `A1` и `A2` завершаются по порядку, а повторно поданный `A3` исполняется один раз.
- [x] **AC-R1.3 (Глобальный лимит и освобождение слотов):** Глобальный лимит считает принятые незавершённые события. Ошибка, паника, таймаут, отмена и закрытие очереди освобождают слот ровно один раз. Все ожидающие получают исход. Число задач и ожидающих ограничено даже при зависшем хендлере.
- [x] **AC-R1.4 (Безопасное выселение, профиль Telega 10 с init / 30 мин idle):** Выселение никогда не прерывает активный ход и непустую очередь; проверяется освобождение очередей, таймеров и памяти (повторить при выходе альбомов в `M2` и персистентности в `M3`).
- [x] **AC-R1.5 (Переносимость ключа):** Ключ не зависит от узла, ID потока и адреса очереди. Передача сессии регистрации другой копии программы между ходами продолжает форму с того же шага без изменения второго чата; хендлеры не знают о размещении.
- [x] **AC-R1.6 (Синхронный допуск в `conversation()` и поллинге):** Одинаковые события под `(chat, sender)` и под `chat` дают совпадающий порядок входа и состояние (повторить на стенде [`T2`](#t2)).
- [x] **AC-R1.7 (Согласованность `conversation()` и `Registry::session_key`):** Личное сообщение от user `7` в chat `7` и inline query от user `7` по умолчанию дают два ключа (`ChatSender(7, 7)` и `User(7)`) со счётчиками `1`, а при `by_user` дают один счётчик `2`.

<a id="ack"></a>

### Граница подтверждений (Acknowledgment boundary)

Тикет локального реестра означает только попадание в очередь в RAM; ожидание тикета сообщает итог хода. Отброс тикета после приёма не отменяет выполнение хода. В `Ask` таймаут прерывает только ожидание; `Signal` может отбрасываться при разрыве. В кластерном режиме приём подтверждает только [реплицируемый журнал (`S6`)](#s6).

| Граница | Что должно соблюдаться при остановке в этой точке |
| --- | --- |
| Локальный отказ | Хендлер не запускается. Курсор источника не может пройти мимо непринятого элемента. |
| Локальная постановка в очередь | Квота зарезервирована. Падение процесса может потерять работу, уже подтверждённую источнику. |
| Завершение локального тикета | Слот освобождается ровно один раз. Успех хендлера не доказывает, что браузер получил ответ. |
| Долговечный приём (`S7`/`S6`) | [`S7` (SQLite)](#s7), [`S5` (PostgreSQL)](#s5) или [`S6` (кворум)](#s6) фиксируют вход и тикет до подтверждения источнику. Повтор после потери ответа находит тот же `seq`. |
| Долговечное завершение (`S7`/`S6`) | Рестарт видит либо незавершённый вход, либо весь зафиксированный результат с намерениями; отдельный эффект ещё может ждать отправки. |
| Попытка доставки (`MSG2`/`DM4`) | После неоднозначной отправки наружу выходит `Unknown`. Повтор допустим только при доказательстве безопасности или после сверки с получателем. |

<a id="r2"></a>

### R2. Запуск и long polling

**Статус:** Реализовано (`M1b`) · **Майлстоун:** M1b · **Зависимости:** [`C1`](#c1), [`C2`](#c2), [`R1`](#r1) · **Код:** [`polling.rs`](../crates/tokio/src/polling.rs), [`poll_http.rs`](../crates/tokio/tests/poll_http.rs), [`resilience.rs`](../crates/tokio/tests/resilience.rs), [standalone Echo 00](../tests/standalone/echo/)

Поллинг работает через тот же реестр, что и ручная подача `Update`. Внешний проект `Echo 00` проверен в CI на закреплённом Rust и MSRV `1.100.0` с двумя прямыми зависимостями (`relega` с `tokio` и `tokio`), `relega-testing` только в `dev-dependencies`, продвижением до `offset = 45` и выходом с кодом `0` по `SIGINT`.

**Критерии приёмки (AC):**
- [x] **AC-R2.1 (Порядок запуска и очистка при ошибке):** Старт валидирует конфиг, запрашивает `getMe` (`BotFullInfo`), готовит режим доставки, синхронизирует команды при включённом [`P4`](#p4) (с `M2`), вызывает `on_start` и открывает приём. Ошибка на любом этапе освобождает созданные ресурсы. Поллинг и вебхук взаимоисключаемы в одном конфиге; сброс pending updates требует явного флага.
- [x] **AC-R2.2 (Настройка и наблюдаемое состояние):** Настраиваются начальный `offset`, таймаут (база Telega: 30 с), лимит батча (100), интервал (1000 мс), подписка, лимит in-flight и `on_stop`. Во время работы читается статус `Starting / Running / Stopped / Failed`. Остановка прерывает и активный long poll, и паузу ретрая.
- [x] **AC-R2.3 (Сдвиг `offset` по принятому префиксу):** Для батча `[41, 43, 44]` после приёма всех трёх следующий `offset = 45` (через пропуски ID); пустой батч `offset` не меняет. Завершение хендлеров не по порядку не портит счётчик in-flight.
- [x] **AC-R2.4 (Коды ошибок и бэкофф):** На `401` и `404` поллер останавливается и сообщает об ошибке один раз. На `409` проверяются конфликт вебхука с восстановлением через `deleteWebhook` и эскалация повторяющихся конфликтов конкурирующих поллеров. Временные ошибки используют backoff от 1 с до 60 с со сбросом при успехе; бюджеты ретраев клиента и поллера проверены совместно.
- [x] **AC-R2.5 (Исчерпание ёмкости и ошибки элементов):** При нулевой свободной ёмкости следующий запрос ждёт освобождения слота. Упавший элемент батча несёт индекс, причину и явно выбранную политику; исключены бесконечный молчаливый цикл и тихий пропуск здоровых событий.
- [x] **AC-R2.6 (Частичный допуск батча под перегрузкой):** Пока `A1` на барьере, из `[41=A2, 43=A3, 44=B1]` принимаются `41` и `44`, а `43` отклоняется. Пока `43` не принят, локальный `offset` остаётся `42`; после освобождения слота `A3` досылается из буфера одного батча, затем `offset = 45` (а с `49=A4` порядок `A2 -> A3 -> A4` и `offset = 50`), `B1` выполняется один раз. (После рестарта с [`S7`](#s7) дубли проверяются по журналу.)

<a id="r3"></a>

### R3. Супервизия, наблюдаемость и graceful shutdown

**Статус:** Реализовано · **Майлстоун:** M3 · **Зависимости:** [`R1`](#r1), [`R2`](#r2) · **Код:** [`registry.rs`](../crates/tokio/src/registry.rs), [`telemetry.rs`](../crates/tokio/src/telemetry.rs), [`supervision.rs`](../crates/tokio/tests/supervision.rs), [`sqlite_kv.rs`](../crates/sqlite/tests/sqlite_kv.rs)

Библиотека никогда не ставит глобальные обработчики сигналов ОС при создании `Bot`: приложение само управляет сигналами или встраивает бота в своё дерево задач.

**Критерии приёмки (AC):**
- [x] **AC-R3.1 (Бюджет рестартов и изоляция падений):** Задан `RestartBudget` за скользящее окно; падение одного владельца дважды и превышение бюджета проверяют восстановление с последней зафиксированной `Arc<S>`, карантин (`RejectReason::RestartLimit`), изоляцию соседних акторов и явные исходы ожидающих запросов. Ошибка хендлера и таймаут не считаются падением задачи; на `turn_timeout` зафиксировано, что async-таймаут не останавливает произвольный блокирующий код (`restart_budget_recovers_committed_state_isolates_siblings_and_quarantines`).
- [x] **AC-R3.2 (Health probe):** Ограниченная по времени проба `Actors::health` возвращает `Healthy` (`200`) или `Draining / Overloaded / Unavailable` (`503`). JSON (`serde` feature) содержит `status`, `sessions`, `in_flight` и `limit`. Проверены зависший реестр (`hung_registry_health_probe_returns_unavailable_within_deadline`) и восстановление при спаде нагрузки (`health_probe_tracks_healthy_overloaded_draining_and_unavailable`, `health_report_serializes_expected_json_fields`).
- [x] **AC-R3.3 (Идемпотентный graceful shutdown):** Два вызова остановки запускают одну последовательность (`on_shutdown` вызывается один раз), быстрая остановка и пробуждение ожидающих в [`C6`](#c6) проверены (`shutdown_runs_hook_once_and_hands_off_unfinished_events_on_timeout`, `fast_shutdown_completes_immediately_and_clears_workers`, `shutdown_hook_wakes_c6_request_queue_waiters`); передача незавершённых ходов в [`S3`](#s3) SQLite `FailureLog` и однократный replay после рестарта проверены (`ac_r3_3_shutdown_timeout_hands_off_unfinished_to_s3_sqlite_and_replays_once_after_restart`).
- [x] **AC-R3.4 (Структурированная телеметрия ядра):** Реализованы `RuntimeEvent` и `TelemetrySink` для жизненного цикла акторов, очередей, лимитов, дедлайнов, паник, карантина и shutdown с изолированными спанами `relega.turn` на конкурентных ходах (`concurrent_turns_keep_telemetry_and_state_isolated`; события подсистем flow/jobs добавляются по мере их внедрения).
- [x] **AC-R3.5 (Приватность и кардинальность):** Токены, тексты пользовательских сообщений, платёжные реквизиты и сырые URL с секретами не попадают в `RuntimeEvent` и логи по умолчанию; user ID не используются как лейблы; пользовательские sink-и подключаются/отключаются с изоляцией паник (`custom_sinks_can_be_attached_detached_and_panicking_sinks_are_isolated`).

<a id="r4"></a>

### R4. Вебхук и вызовы API в HTTP-ответе

**Статус:** Реализовано · **Майлстоун:** M3 · **Зависимости:** [`C2`](#c2), [`C3`](#c3), [`P4`](#p4), [`R1`](#r1), [`R3`](#r3) · **Код:** [`crates/tokio/src/webhook.rs`](../crates/tokio/src/webhook.rs), [`crates/axum`](../crates/axum/src/lib.rs), [`examples/webhook`](../examples/webhook/src/main.rs), [`r4_webhook.rs`](../crates/axum/tests/r4_webhook.rs)

Ядро приёма и решения об ответе не зависит от веб-фреймворка и не встраивает HTTP-сервер. Первая цель на Rust: адаптер под Axum (`relega-axum`) и пример встраивания в существующее HTTP-приложение (`examples/webhook`, паритет `telega_wisp` и `telega_mist`).

**Таблица HTTP-ответов вебхука:**

| Входящий запрос | Наблюдаемый результат |
| --- | --- |
| Другой путь / эндпоинт | Передаётся следующему обработчику приложения. |
| Отсутствующий или неверный секретный заголовок | `401`, актор не создаётся, тело не читается. |
| Идёт shutdown, недоступен журнал (logged mode) или переполнена очередь для нового события | `503`. |
| Подтверждённый дубликат при полной очереди и доступном журнале | `200` без запуска нового хода. |
| Битый JSON или превышение лимита тела (пример Mist: 4 000 000 байт) | `400` или `413` соответственно. |
| Валидное событие | `200` после приёма: пустое тело или один допустимый вызов API. |
| `GET /healthz` (путь настраивается) | Тот же статус и JSON, что в [`R3`](#r3). |

**Критерии приёмки (AC):**
- [x] **AC-R4.1 (Регистрация `setWebhook` и проверка секрета):** Консистентные URL и path, явный или CSPRNG-сгенерированный секрет, IP, сертификат, `max_connections`, автоматический вывод `allowed_updates` и публикация команд через [`P4`](#p4) (`WebhookHandle::setup` / `setup_with_commands`, проверено в [`p3_p4_p7_runtime.rs`](../crates/tokio/tests/p3_p4_p7_runtime.rs)) и явный `drop_pending_updates`; отмена `setup()` освобождает claim, взаимное исключение с поллингом, нормализация C1 empty/ambiguous/unknown (`future_event.x = 7`) и всех 29 видов `P1`, constant-time проверка секрета до чтения тела, редактирование секрета из `Debug`/`Display` (`ac_r4_1_set_webhook_registration_cancel_safety_secret_redaction_and_all_29_p1_kinds`).
- [x] **AC-R4.2 (Реальный HTTP-тест всех строк таблицы):** Реальный TCP-сервер Axum: `bytes_read == 0` на `401` (отсутствующий и неверный секрет), лимит тела `413` в т.ч. для chunked без `Content-Length`, чужие роуты, `/readyz`, `NoKey -> 200` в logged mode, насыщение очереди с различием `503` (новое) и `200` (подтверждённый дубликат), `503` на shutdown и телеметрия `RuntimeEvent::WebhookOutcome` (`ac_r4_2_real_http_table_zero_bytes_on_401_chunked_413_and_full_queue_dup_vs_new`).
- [x] **AC-R4.3 (Оптимизация webhook reply):** По умолчанию вызовы идут через клиент (проверено); при явном `AckBoundary::InMemory { allow_webhook_reply: true }` допускается ровно один подходящий JSON POST (`answerCallbackQuery`, `deleteMessage`, `setMessageReaction`, `sendChatAction` и явный fire-and-forget текст); второй вызов, файл и вызов, требующий результата, идут через обычный клиент (`ac_r4_3_webhook_reply_default_off_five_eligible_methods_and_fallback_rules`).
- [x] **AC-R4.4 (Гонка дедлайна и запрет `message_id = -1`):** Атомарный слот гарантирует ровно один путь в гонке с дедлайном и изоляцию слота при конкурентном дубликате `update_id`; таймаут отдаёт пустой `200` с продолжением в фоне; возвращается `WebhookSendOutcome::UnconfirmedInResponse` без фейкового `message_id = -1` (`ac_r4_4_deadline_race_concurrent_dup_and_timeout_continues_in_background`).
- [x] **AC-R4.5 (Граница подтверждений в logged mode):** Обязательный явный `AckBoundary`; запрет webhook reply в logged mode (`ConfigError::WebhookReplyRequiresInMemory`), невозможность `200` до коммита, `503` при ошибке/`Unknown`/конфликте payload, реальные OS child-process краши через `WebhookHandle::handle_body` до и после коммита с восстановлением 1 хода (valid + rejected), повтор возвращает тот же `seq` без второго хода, исходящие строго через `LoggedWebhookResponder` -> `durable_outbox` (`ac_r4_5_and_ac_msg2_5_logged_mode_stalled_commit_crash_recovery_and_outbox`).

<a id="r5"></a>

### R5. Одноранговый кластер без лидера

**Статус:** Реализовано (1-й кластерный майлстоун) · **Зависимости:** [`R1`](#r1), [`S6`](#s6) · **Код:** [`crates/cluster-net`](../crates/cluster-net/src/lib.rs), [`r5_r6_network_and_handoff.rs`](../crates/cluster-net/tests/r5_r6_network_and_handoff.rs)

Tokio-драйвер TCP + mTLS (`relega-cluster-net`) подключён к Sans-I/O ядру `relega-cluster` с SWIM-обнаружением пиров, SHA-256 HRW-размещением, неголосующими воркерами и реальными процессами.

**Критерии приёмки (AC):**
- [x] **AC-R5.1 (Seed-подключение и динамический воркер):** `A`, `B`, `C` соединяются через seed-адреса; при остановке `A` узлы `B` и `C` продолжают обслуживать агентов; неголосующий воркер `D` присоединяется через `B`, узнаёт `C` и выполняет ходы, не меняя состав голосующих. Проверены чужой `cluster_id`, несовместимая версия и подмена сертификата/идентичности.
- [x] **AC-R5.2 (HRW-размещение и конкурирующий `Claim`):** Воспроизводится эталонный HRW-вектор (`"7/pair/42/42" -> shard 244, A > C > B`), исключаются `Draining` и нулевая ёмкость; конкурирующий `Claim` даёт ровно одного владельца и отказ `Stale`; боты изолированы.
- [x] **AC-R5.3 (Перегрузка очереди и потеря уведомления):** Проверены backpressure на приём с резервом управляющих команд, пробуждение/догонка отстающего узла по `Sync`/`Barrier` без нового трафика и отсутствие бесконечной пересылки.
- [x] **AC-R5.4 (Сетевое разделение и фенсинг эпох):** При сплите `{A}` и `{B, C}` узел `A` возвращает `Unknown` и не получает грантов; опровержение ложного подозрения по `incarnation`, возврат с новым монотонным `boot_id`; приостановленный воркер `D` после `Recover` на `B` получает `Rejected(Stale)` на поздний `Finish`.

<a id="r6"></a>

### R6. Живая миграция актора между машинами

**Статус:** Реализовано (2-й кластерный майлстоун) · **Зависимости:** [`R5`](#r5), [`S2`](#s2) · **Код:** [`node.rs`](../crates/cluster-net/src/node.rs), [`r5_r6_network_and_handoff.rs`](../crates/cluster-net/tests/r5_r6_network_and_handoff.rs), [`distributed_chats`](../tests/distributed_chats/main.rs)

Живая миграция регистрации (`Profile::step`) и адресуемой комнаты [`DM3`](#dm3) между узлами TCP+mTLS по протоколу `Drain`/`Activate`/`Abort`/`Recover` с реальными крашами дочерних OS-процессов.

**Критерии приёмки (AC):**
- [x] **AC-R6.1 (Миграция регистрации без простоя соседей):** На `A` запускается регистрация (`"Anya"` -> `"Save name Anya?"`), чат мигрирует на `B`, ответ `"yes"` через `A` сохраняется на `B` с одним `"Done"`, пока второй пользователь на `A` продолжает работу без остановки.
- [x] **AC-R6.2 (Приём во время handoff):** События, поступающие до, во время `Drain` и после `Activate` через разные узлы, сохраняют непрерывный `seq`, инвариантность партиции и порядок исполнения на `B` (включая симуляцию полного инбокса). Для in-memory коротких ожиданий [`D1`](#d1) плановая миграция откладывается.
- [x] **AC-R6.3 (`Abort` и защита от устаревших эпох):** Несовместимая схема на `B` выполняет `Abort` с повышением эпохи; поздний `Activate` отклоняется как `Stale`; цикл `A -> B -> A` фенсит старый грант `A`; проверен `Command::Fail` на живом узле с сохранением головы очереди.
- [x] **AC-R6.4 (Полная матрица сбоев протокола):** Реальный краш OS-дочернего процесса при `Activate` с восстановлением кворумом и обе ветки гонки `Finish` vs `Recover` проверены в `r5_r6_network_and_handoff.rs` (в дополнение к полной матрице `tests/distributed_chats/main.rs`); неопределённые неидемпотентные отправки фиксируют `Unknown` без автоповтора.

---

<a id="track-storage"></a>

## 11. Трек S. Хранилище, восстановление и фоновые задачи (`S1`-`S8`)

Источник: [docs/roadmap/storage.md](roadmap/storage.md) · ADR: [durable-turns](decisions/proposed/architecture/durable-turns.md)

В [групповом боте 08](#parity-examples) один участник отправил 2 сообщения, второй 3, а соседний чат ещё 4: до обработки `/stats` первый участник видит личный счётчик `2`, групповой `5`, глобальный `9`. Эти данные нельзя хранить в одной копии сессии.

### Матрица владения данными и сроков жизни

| Данные | Владелец мутаций | Срок жизни |
| --- | --- | --- |
| Факт авторизации, локаль текущего запроса | Одно событие ([`P3`](#p3)) | До возврата из хендлера |
| Локальная квитанция и ожидающий факт ([`DM2`](#dm2)) | Владелец одной сущности | Последний исход и не более 1 факта; теряются при сбросе |
| WebSocket-соединение, активный писатель ([`A2`](#a2)) | Веб-адаптер | До разрыва; реконнект даёт нового писателя тому же актору |
| Текущий шаг личной формы, личный счётчик | Владелец ключа ([`R1`](#r1)) | До выселения; при персистентности до TTL или удаления |
| Счётчик чата, кросс-чатовый профиль, глобальный флаг | `Store` и атомарная операция хранилища | По политике значения |
| Незавершённое бронирование | Инстанс [`D2`](#d2) (имя, ключ, версия, история) | До завершения или очистки |
| Завершённая бронь, платёж, выданный товар | Прикладная доменная БД с операционным ключом | По правилам приложения; удаление сцены их не стирает |

### Профили хранилищ и границы восстановления

| Профиль | Граница восстановления | Статус и требования к проверке |
| --- | --- | --- |
| **Memory** | Только живой владелец; падение процесса теряет работу и квитанции | Текущий реестр и локальная сущность; проверка квот и выселения без диска |
| **SQLite** | Один хост и одна БД для [двух транзакций (`S7`)](#s7) | Первая долговечная цель: WAL на локальном файле, включённый и проверенный `synchronous=FULL` на каждом писателе, проверка ошибок при коммите; рестарт процесса и потеря питания на целевой ФС проверяются раздельно |
| **PostgreSQL** | Несколько воркеров с общей транзакционной БД | Реализовано (`relega-postgres`, `cargo relega test backends`): покрывает `PostgresKvStore` (`S1`/`S2`/`S4`/`S5`) и многозаписный `PostgresDurableHost` (`S7`/`MSG2`/`MSG3`/`MSG5`/`S8`) на живом PostgreSQL 17 с независимыми соединениями, фенсингом устаревших владельцев и OS child-process краш-матрицами `S7`/`S8.3` |
| **Redis / Valkey** | KV-хранилище паритета с нативным TTL и атомарным Lua CAS | Реализовано (`relega-redis`, `cargo relega test backends`): проверено на живом Redis 7.4 и отдельным прогоном на живом Valkey 8 без пропусков; изолировано от минимального и PostgreSQL-графов |
| **Flash** | Одно устройство, ограниченное локальное состояние и ожидающая работа | Хост-модель `FlashStore` реализована в `crates/device`; аппаратные [тесты на плате (`H4`/`H5`)](#flash) открыты |
| **Replicated** | Одна партиция, три независимых голосующих, кворум 2 из 3 | [`S6`](#s6) реализован (`relega-cluster-net`, TCP+mTLS, `fsync`); локальный бэкап БД не восстанавливает полномочия потерянного голосующего |

<a id="s1"></a>

### S1. Единый контракт, in-memory и SQLite

**Статус:** Реализовано (`M3`) · **Зависимости:** [`B0`](#b0) · **Код:** [`relega-storage`](../crates/storage/src/kv.rs), [`conformance.rs`](../crates/storage/src/conformance.rs), [`relega-sqlite`](../crates/sqlite/src/kv.rs), [`sqlite_kv.rs`](../crates/sqlite/tests/sqlite_kv.rs)

Переносимый набор тестов совместимости `verify_kv_backend` прогоняется поверх `MemoryStore` с `ManualClock` (без фоновых таймеров) и файлового `SqliteStore` (`WAL`, проверенный `PRAGMA synchronous=FULL`, `BEGIN IMMEDIATE`). Драйвер БД изолирован в `relega-sqlite`.

**Критерии приёмки (AC):**
- [x] **AC-S1.1 (Базовые операции и точный TTL):** `get`, `set`, идемпотентный `delete`, сброс TTL перезаписью, точная граница истечения в `get`/`scan`/`compare_and_set`, категоризация ошибок бэкенда (`verify_kv_backend`).
- [x] **AC-S1.2 (Атомарный `compare_and_set`):** Создание, замена, отказ при устаревшей версии без продления TTL, конкурентная гонка двух писателей, отделение `CasOutcome::Conflict` от `StorageError` (`verify_kv_backend`).
- [x] **AC-S1.3 (Пагинированный `scan` и `scan_all`):** Курсорная пагинация, литералы `_`, `%`, `*`, `?` и Unicode, неполные/точные/пустые страницы с продолжением и ошибка на 2-й странице (`verify_kv_backend`).
- [x] **AC-S1.4 (SQLite и изоляция):** Реопен после рестарта, идемпотентная ремиграция, валидируемое имя таблицы, конкурентность двух соединений SQLite, отсутствие таймеров в `MemoryStore`, изоляция пространств имён через `NamespacedStore` (`ac_s1_sqlite_passes_conformance_wal_synchronous_full_reopen_and_two_connections`).

<a id="s2"></a>

### S2. Версионирование сессий и общий `Store`

**Статус:** Реализовано (`M3`) · **Зависимости:** [`S1`](#s1), [`R1`](#r1) · **Код:** [`session.rs`](../crates/storage/src/session.rs), [`storage.rs`](../crates/storage/tests/storage.rs), [`sqlite_kv.rs`](../crates/sqlite/tests/sqlite_kv.rs)

**Критерии приёмки (AC):**
- [x] **AC-S2.1 (Политики записи и флаг dirty):** `PersistOnChange`, `PersistAlways`, сохранение dirty и повтор при сбое записи, честный `EvictStatus::LostDirtyState` (`ac_s2_1_persist_policies_dirty_retry_and_eviction_honesty`).
- [x] **AC-S2.2 (Ошибки чтения и битый JSON):** `FailUpdate`, `ReadOnly`, `UseDefault`, изоляция каналов `(app, channel)`, карантин битого JSON с сохранением сырых байт и явный `ResetToDefault` (`ac_s2_2_read_failure_policies_channel_isolation_and_corrupt_quarantine`).
- [x] **AC-S2.3 (Версионирование и миграции схемы):** `v0` без обёртки, `v1 -> v2`, повторное чтение, неизвестная будущая версия, сохранность исходных байт при ошибке миграции (`ac_s2_3_versioned_migrations_preserve_raw_bytes_on_failure_and_reject_future`).
- [x] **AC-S2.4 (Общий `Store` без локального кэша):** `SharedStore` по `Chat`/`User`/`Global`/`Custom` ключам, 100+100 конкурентных инкрементов == `200` на памяти и двух соединениях SQLite, немедленный выход на `StorageError` (`ac_s2_4_shared_store_concurrent_200_and_backend_errors_do_not_loop`, `ac_s1_sqlite_passes_conformance_wal_synchronous_full_reopen_and_two_connections`).
- [x] **AC-S2.5 (Фенсинг прав записи по эпохе владельца):** `claim_owner` + `OwnerEpoch` блокирует устаревшего писателя `A` до и после записи `B` даже при совпадающей ревизии; проверено на памяти и при рестарте SQLite (`ac_s2_5_owner_epoch_fencing_blocks_stale_writer_before_and_after_new_owner_write`, `ac_s2_sqlite_registration_survives_restart_and_fences_stale_owner`).

<a id="s3"></a>

### S3. Дедупликация, журнал ошибок и ручной replay

**Статус:** Реализовано (`M3`) · **Зависимости:** [`S1`](#s1), [`R1`](#r1), [`P3`](#p3) · **Код:** [`dedup.rs`](../crates/storage/src/dedup.rs), [`storage.rs`](../crates/storage/tests/storage.rs), [`sqlite_kv.rs`](../crates/sqlite/tests/sqlite_kv.rs)

**Критерии приёмки (AC):**
- [x] **AC-S3.1 (Скоупы квитанций и жизненный цикл резервации):** `DedupScope::{Telegram, Entity, Web}`, атомарная резервация, конфликт при смене payload, TTL завершённого тикета с момента завершения, активная резервация без TTL-истечения с продлением аренды, удаление тикета и безопасный `release` (`ac_s3_1_atomic_reservations_conflict_completion_ttl_and_release`).
- [x] **AC-S3.2 (Недоступность хранилища и истечение лока):** `FailureMode::{FailClosed, FailOpenBestEffort}`, переход истёкшей аренды к `B` с блокировкой `complete`/`release` устаревшего `A` (`ac_s3_2_lease_takeover_fencing_and_outage_modes`).
- [x] **AC-S3.3 (Журнал ошибок / failure log):** `FailureLog` с TTL, пагинацией по ID, обновлением причины без дублей и явной ошибкой при сбое хранилища (`ac_s3_3_s3_4_and_s3_5_failure_log_manual_replay_and_operation_key`).
- [x] **AC-S3.4 (Ручной replay с проверкой прав):** `ManualReplayer` с проверкой текущих прав, удалением только успешных записей и отчётом `ReplayReport` (`succeeded`/`failed`/`unreadable`/`unauthorized`) (`ac_s3_3_s3_4_and_s3_5_failure_log_manual_replay_and_operation_key`).
- [x] **AC-S3.5 (Операционный ключ доменной БД):** `OperationLedger::commit_once` предотвращает дубликат доменной мутации при повторном прогоне после сбоя (`ac_s3_3_s3_4_and_s3_5_failure_log_manual_replay_and_operation_key`).

<a id="s4"></a>

### S4. Одноразовые и периодические задачи (`jobs`)

**Статус:** Реализовано (`M3`) · **Зависимости:** [`S1`](#s1), [`S2`](#s2), [`R1`](#r1) · **Код:** [`schedule.rs`](../crates/storage/src/schedule.rs), [`sqlite/durable.rs`](../crates/sqlite/src/durable.rs), [`jobs.rs`](../crates/tokio/src/jobs.rs), [`s4_msg5_schedules.rs`](../crates/sqlite/tests/s4_msg5_schedules.rs)

Порт `telega/jobs` и фонового контекста. На диске хранятся имя обработчика, целевой ключ, payload, время запуска и опциональный интервал. Закрывает базовый планировщик (атомарная подача в инбокс + сдвиг расписания реализована в [`MSG5`](#msg5)).

**Критерии приёмки (AC):**
- [x] **AC-S4.1 (Управление задачами под виртуальными часами):** `Scheduler` (`run_after`, `run_every`, отмена до и во время выполнения `cancel`/`cancel_running`, `list_pending`, регистрация обработчиков по имени и замена по ID `generation`); старый таймер никогда не запускает заменённую задачу (`ac_s4_1_to_s4_3_scheduler_virtual_clock_restart_cas_and_crash_window`).
- [x] **AC-S4.2 (Переживание рестарта SQLite):** `/remind 2 water` переживает закрытие SQLite и запуск реального нового OS-процесса; просроченные задачи срабатывают немедленно; неизвестные обработчики сохраняют данные задачи для следующего деплоя; возобновление периодической задачи не запускает burst (`ac_s4_1_to_s4_3_scheduler_virtual_clock_restart_cas_and_crash_window`, `ac_msg5_2_late_missed_ten_intervals_without_burst_and_unknown_handler_preservation`).
- [x] **AC-S4.3 (Конкуренция двух планировщиков):** Два инстанса конкурентно используют CAS (`assert_eq!(winners, 1)`), сдвиг `next_run_ms` до исполнения, реальный OS child-process краш между claim и исполнением (`CrashPoint::AfterS4ClaimBeforeExecute`, документированный пропуск одного запуска), паники изолированы и не перепланируют побочные эффекты (`ac_s4_1_to_s4_3_scheduler_virtual_clock_restart_cas_and_crash_window`, `ac_s4_4_context_retries_exhaustion_quiescent_shutdown_and_telemetry`).
- [x] **AC-S4.4 (Фоновый контекст и остановка):** Временные ошибки создания контекста ретрятся с реальным бюджетом Telega под виртуальными часами (5 попыток, шаг 60с, включая проверку исчерпания и немедленной отмены сна); фоновая задача видит сервисы и цель ответа, мутирует сессию через владельца ключа, запрещает интерактивное ожидание (`JobError::InteractiveWaitDisallowed`), спокойно завершает вложенные задачи (`quiescent shutdown`) и эмитит телеметрию `RuntimeEvent` (`ac_s4_4_context_retries_exhaustion_quiescent_shutdown_and_telemetry`).

<a id="s5"></a>

### S5. PostgreSQL, Redis и совместимые серверы

**Статус:** Реализовано (`M5`) · **Зависимости:** [`S1`](#s1) · **Код:** [`crates/postgres`](../crates/postgres/README.md), [`crates/redis`](../crates/redis/README.md), [`xtask/src/backends.rs`](../xtask/src/backends.rs), [`postgres_s5.rs`](../crates/postgres/tests/postgres_s5.rs), [`redis_s5.rs`](../crates/redis/tests/redis_s5.rs), [`.github/workflows/ci.yml`](../.github/workflows/ci.yml)

Подключаемые крейты `relega-postgres` (`tokio-postgres`) и `relega-redis` (`redis` с атомарным Lua 5.1 CAS) изолированы взаимоисключающими правилами `Build::PostgresBackend` / `Build::RedisBackend` в [`xtask/src/graph.rs`](../xtask/src/graph.rs). Полный живой прогон без пропусков выполняется командой `cargo relega test backends` и джобом `backends` в CI.

**Критерии приёмки (AC):**
- [x] **AC-S5.1 (PostgreSQL):** Миграция на пустой и существующей БД, лимит идентификаторов PostgreSQL 63 байта (`NAMEDATALEN`), пользовательские имена таблиц, идемпотентная ремиграция, конкурентный CAS с двух соединений, rollback транзакции, истечение по TTL при чтении и индексный префиксный `scan`; отдельно проверен многозаписный `PostgresDurableHost` с реальными OS child-process краш-тестами `S7`/`S8.3`, фенсингом владельцев, `MSG2`, `MSG3`, `MSG5` (включая гонку отмены расписания) и `S8` в [`postgres_s5.rs`](../crates/postgres/tests/postgres_s5.rs).
- [x] **AC-S5.2 (Redis / Valkey):** Нативный `PX` TTL (включая безопасный clamp `Duration::MAX` и `Duration::ZERO`), атомарный Lua CAS, многостраничный `SCAN` с непрозрачным курсором, экранированием спецсимволов и дедупликацией при рехэше, восстановление после разрыва соединения (с поколенческим фенсингом) и таймауты в [`redis_s5.rs`](../crates/redis/tests/redis_s5.rs). Совместимость с Valkey 8 подтверждена отдельным прогоном против контейнера `valkey/valkey:8-alpine`.
- [x] **AC-S5.3 (Полный проверочный прогон и CI):** Для PostgreSQL 17, Redis 7.4 и Valkey 8 через `cargo relega test backends` (подключено в джоб `backends` [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) без пропусков) проходят [`S1`](#s1), реальный [`T2`](#t2) (`Registry::keyed_with_loader`, backpressure, рестарт, `FailureLog`/`ManualReplayer`), конкурентный счётчик [`S2`](#s2), два планировщика [`S4`](#s4) (`run_after` и `run_every`), `MSG5` `WorkflowMachine` и восстановление персистентного [`D2`](#d2) `relega-flow` (`FlowEngine` + `KvFlowStore`, шаг назад, дедупликация доставки, изоляция сессий и логический TTL `AC-D2.4` в `ac_s5_3_postgres_d2_persistent_flow_recovery_back_dedup_and_ttl` и `ac_s5_3_redis_or_valkey_d2_persistent_flow_recovery_back_dedup_and_ttl`). Ни один драйвер не попадает в минимальный или соседний граф (`cargo relega graph`).

<a id="s6"></a>

### S6. Реплицируемый журнал партиций на реальных дисках

**Статус:** Реализовано (нужен для [`R5`](#r5)) · **Зависимости:** [`B0`](#b0) · **Код:** [`codec.rs`](../crates/cluster/src/codec.rs), [`disk.rs`](../crates/cluster-net/src/disk.rs), [`node.rs`](../crates/cluster-net/src/node.rs), [`s6_disk_and_quorum.rs`](../crates/cluster-net/tests/s6_disk_and_quorum.rs)

Перенос [тестов репликации](../crates/cluster/tests/network.rs) с виртуальных дисков на независимые процессы с реальными `fsync`-дисками, IEEE CRC32-образами и контрактом драйвера (`Persisted` только после durable flush).

**Критерии приёмки (AC):**
- [x] **AC-S6.1 (Долговечность голосования и восстановление решений):** Реальные OS-дочерние краш-тесты (`BeforeWrite`, `AfterTempSyncBeforeRename`, `AfterRenameBeforeNotify`) подтверждают, что ни одна реплика не забывает выданный promise; во всех 9 комбинациях пар реплик на реальных дисках выбранная команда восстанавливается при подавлении `Learn`; периодический `Sync`/`Barrier` догоняет отстающий узел без нового трафика.
- [x] **AC-S6.2 (Приём и отказы диска/кворума):** Изолированный голосующий возвращает `ClusterError::Unknown` (никогда не неподтверждённый успех), а повтор через выжившее большинство возвращает исходный `seq` и отклоняет конфликт payload.
- [x] **AC-S6.3 (Атомарность завершения хода):** `Finish` атомарно сохраняет снапшот, курсор и упорядоченные намерения; догоняющая реплика получает идентичный снапшот, очередь и квитанции.
- [x] **AC-S6.4 (Catch-up и защита членства):** Отстающая реплика догоняет журнал; пустой диск под старой идентичностью (`EmptyDiskRejoin`), битый CRC32 и несовпадающая конфигурация (`ConfigMismatch`) отклоняются при старте; динамические пиры не меняют `voters`.
- [x] **AC-S6.5 (Скоуп квитанций и внешние эффекты):** Повторное открытие партиции сохраняет entity-скоуп (`DM3`) и квитанции; устаревший и внеочередной `Ack` отклоняются; внешняя доставка покрыта тестами [`DM4`](#dm4).
- [x] **AC-S6.6 (Замеры и резерв квоты):** Замерены латентность 10 коммитов и размер образа диска; перегрузка `max_pending_admits` возвращает `AdmissionBackpressure`, не блокируя управляющие команды (`Barrier` / `Finish`).

<a id="s7"></a>

### S7. Однопроцессный intake и восстановление на SQLite

**Статус:** Реализовано (ранний `M3`) · **Зависимости:** [`R2`](#r2), SQLite из [`S1`](#s1), кодек [`S2`](#s2), правила тикетов [`S3`](#s3) · **Код:** [`sqlite/durable.rs`](../crates/sqlite/src/durable.rs), [`polling.rs`](../crates/tokio/src/polling.rs), [`durable_s7_msg2_msg3.rs`](../crates/sqlite/tests/durable_s7_msg2_msg3.rs)

Подключаемый (opt-in) logged mode на одном файле SQLite (`WAL` + проверенный `PRAGMA synchronous=FULL`) с двумя атомарными транзакциями, пред-отправочным захватом эффекта и реальными OS-дочерними краш-тестами (`abort()`).

#### Логические записи долговечного хранилища

| Запись | Восстанавливаемые данные | Правило хранения (retention) |
| --- | --- | --- |
| `Actor` | Адрес, схема, ревизия, эпоха владельца, снапшот, завершённый `seq` | До явного удаления или безопасной замены; один TTL сессии не может удалить ожидающую работу |
| `Inbox` | Адрес, `seq` приёма, сырой вход и кодек, идентичность, попытки, время следующего повтора | Удерживать голову до завершения или явного терминального решения |
| `Receipt` | Скоуп идентичности, данные сверки payload, исходный `seq`, статус, кэшированный ответ или отказ | Держать в пределах окна повторов и незакрытых пропусков источника; не протухать активную резервацию |
| `Outbox` | Стабильный ID эффекта, цель, payload, порядок, claim, попытки, исход | Держать pending и `Unknown` до сверки; завершённые доказательства в окне повторов получателя |
| `Timer` | ID расписания, цель, команда, срок, периодичность, ID срабатывания | До отмены или атомарного приёма срабатывания |
| `Failure log` | Ссылка на вход или payload, причина, попытки, метки времени | Явное окно инспекции и replay; неразрешённая работа хранится независимо |
| `Event stream & subscriptions` (опц.) | Упорядоченные версионированные факты по адресу и подтверждённый курсор каждого подписчика | Применять [`S8`](#s8) до удаления истории, нужной для восстановления или catch-up |

#### Матрица краш-тестов SQLite (`S7`)

| Точка убийства процесса | Что должно наблюдаться после рестарта с тем же файлом |
| --- | --- |
| До коммита приёма (`Admission`) | Приём не подтверждён; повторная доставка может попасть в очередь |
| После коммита приёма, до ответа или старта хендлера | Событие доступно без повторной доставки; дубликат находит существующий `seq` |
| Внутри транзакции завершения (`Completion`) | Либо событие остаётся в очереди и форма ждёт `yes`, либо имя сохранено, ход завершён и записано одно намерение отправить `Done` |
| После приёма `sendMessage` сервером, до записи исхода | Имя сохранено один раз; в логе статус `Unknown`; ретрай и рестарт не вызывают вторую автоматическую отправку |

**Критерии приёмки (AC):**
- [x] **AC-S7.1 (Первая транзакция: `Admission`):** Атомарная запись входа, ключа, `seq` и тикета в `BEGIN IMMEDIATE`; дубликат работает при полном инбоксе, изменённый payload даёт `Conflict`, сдвиг `offset` поллинга только после коммита (`ac_s7_rows_1_and_2_admission_crash_recovery_and_full_inbox_dedup`).
- [x] **AC-S7.2 (Вторая транзакция: `Completion`):** Атомарная проверка головы, ревизии, владельца и эпохи; единый коммит снапшота, курсора, квитанции, операционного ключа (`durable_domain_ops`), фактов `MSG3` и упорядоченных намерений (`ac_s7_rows_3_and_4_completion_and_effect_claim_crash_recovery`).
- [x] **AC-S7.3 (Захват эффекта и отправка: `Effect claim`):** Захват эффекта на диск до сетевого вызова, все 4 строки матрицы крашей на реальных дочерних OS-процессах, переход незавершённого неидемпотентного claim в `Unknown` и авторизованная сверка (`ac_s7_rows_3_and_4_completion_and_effect_claim_crash_recovery`, `ac_msg2_3_idempotent_redelivery_and_unknown_blocking`).
- [x] **AC-S7.4 (Удержание тикетов за пропуском в батче поллинга):** Реальный `Polling::from_updates(...).durable_ingress(...)` удерживает тикет `44` за пропуском `43` поверх истёкшего TTL и рестарта, дедуплицирует `44` при `[43, 44]`, сдвигает `offset = 45` и разрешает прунинг после подтверждения (`ac_s7_4_polling_retains_ticket_44_past_gap_43_across_restart_until_offset_45`).

<a id="s8"></a>

### S8. Опциональный event sourcing и безопасная компакция

**Статус:** Реализовано · **Майлстоун:** Этап 4 · **Зависимости:** [`DM2`](#dm2), транзакционный хост [`S7`](#s7) · **Код:** [`event_sourcing.rs`](../crates/storage/src/event_sourcing.rs), [`durable.rs`](../crates/storage/src/durable.rs), [`sqlite/durable.rs`](../crates/sqlite/src/durable.rs), [`postgres/durable.rs`](../crates/postgres/src/durable.rs), [`s8_event_sourcing.rs`](../crates/sqlite/tests/s8_event_sourcing.rs), [`reconfig_and_compaction.rs`](../crates/cluster-net/tests/reconfig_and_compaction.rs)

По умолчанию сохраняются снапшоты; поток фактов подключается опционально поверх единого контракта `DurableHost` (`RetentionPolicy`, `EventSourcingError`, `VerifiedCheckpoint`, `ReplaySnapshot`, `replay_aggregate`, `EventSourcedReplayEngine`) в памяти, SQLite и PostgreSQL. Контракт replay относится к доменным фактам, а консенсус-лог реплик сжимается отдельным механизмом (`PartitionSnapshot` + `InstallSnapshot`).

**Критерии приёмки (AC):**
- [x] **AC-S8.1 (Атомарная запись фактов по ревизии потока):** В фенсированной транзакции завершения (`complete_turn_guarded`) версионированные факты дописываются строго с CAS по `stream_revision` адреса и проверкой `StreamRevisionGuard` на соответствие `FactSpec::stream_id`; повтор команды не дописывает факт дважды; записанный отказ продвигает курсор инбокса без сдвига `stream_revision`; конкуренция двух писателей на `complete_turn_guarded` проверена в Memory, SQLite и PostgreSQL.
- [x] **AC-S8.2 (Сравнение полного replay и чекпоинта на 1 000):** Полный replay из атомарного `ReplaySnapshot` совпадает с проверенным CRC32-чекпоинтом на ревизии `1 000` плюс суффикс строго через `Aggregate::evolve` (эмпирически подтверждено отсутствие повторных решений, сдвига таймеров, публикаций и исходящих отправок). Проверены миграции схем фактов и снапшотов (`v1 -> v2`), отклонение неизвестных схем фактов и снапшотов, строгий `EventSourcingError::HistoryGap` и битый снапшот (откат выполняется только при доверенном чекпоинте и полном суффиксе).
- [x] **AC-S8.3 (Безопасная компакция под крашами):** Монотонный двухфазный чекпоинт (`Staging -> Active -> Superseded`, с отклонением не-`Staging`, отката позиции и битых staging-снимков через `DurableError::CheckpointInvalid`) устанавливается и верифицируется по CRC32 до прунинга. Проверены реальные OS child-process краши `abort()` до установки, после установки до промоута, после промоута до прунинга и во время прунинга на SQLite и PostgreSQL: каждый рестарт восстанавливает идентичное состояние и ожидающую работу (инбокс, таймеры, outbox, квитанции, подписки). История для аудита (`audit_retain_from`), [курсоров подписчиков (`MSG3`)](#msg3) (`BlockActive`) и проекций удерживается `RetentionPolicy` либо переводится в `AllowResyncWithCheckpoint` с полной `resync_subscription` догонкой суффикса; gap курсора никогда не пропускается молча.
- [x] **AC-S8.4 (Независимый прунинг квитанций):** Квитанции удаляются отдельно (`prune_completed_receipts` + `confirm_source_offset`, `Command::PruneReceipts`) по правилам окна повторов и подтверждения источника. Повтор через границу компакции возвращает сохранённый результат, а ожидающий эффект сохраняет свой `DurableEffectId` после прунинга исходного события.
- [x] **AC-S8.5 (Отдельная компакция лога реплик):** Усечение консенсус-лога (`Event::Compact` / `ClusterNode::compact_shard`) сохраняет полный `PartitionSnapshot`, метаданные голосования (`promised`, `accepted`, монотонный `counter`), удержанные тикеты, эпохи, очереди и outbox, а отстающие голосующие догоняют кворум через аутентифицированный чанкованный `Message::InstallSnapshot`; проверено TLC (`RelegaReconfigCompaction.tla`, `3->3`/`3->5`/`5->3`, `MaxSlot=3`, `MaxBallot=2`) и реальными дисковыми краш-тестами (`reconfig_and_compaction.rs`).

---

<a id="track-cluster"></a>

## 12. Трек Cluster. Выход кластера из симулятора на три машины

Источник: [docs/roadmap/cluster.md](roadmap/cluster.md) · Код: [`relega-cluster`](../crates/cluster/README.md), [`distributed_chats`](../tests/distributed_chats/main.rs) · ADR: [distributed-chats](decisions/proposed/architecture/distributed-chats.md)

**Цель:** перенести одного stateful-агента с машины `A` на `B` прямо во время поступления событий, сохранив ключ, состояние и порядок очереди без простоя других акторов на `A`.

### Что уже воспроизводится в симуляторе (`cargo relega test cluster`)

В тесте `handoff_keeps_accepting_and_preserves_the_order_of_the_inbox` (ёмкость инбокса 2, виртуальные диски и пакеты, без HTTP):

| Событие | Подтверждённый результат |
| --- | --- |
| Принять `41 = Anya`, назначить `A`, начать ход 1, запросить handoff на `B` | `seq = 1`. Пока ход 1 не завершён, `B` не получает владение. |
| Во время handoff принять `55 = yes`, потерять ответ, повторить через `C` | Оба вызова возвращают `seq = 2`. Замена `"yes"` на `"no"` под тем же ID даёт конфликт. |
| Подать `13 = /name` до и после завершения хода 1 | Сначала очередь полна; после освобождения слота получает `seq = 3`, несмотря на `13 < 55`. |
| Активировать `B` со снапшотом после хода 1 и потерять ответ активации | `A` не может откатить завершённый handoff или начать ход 2; `B` выполняет `2`, затем `3`. |
| Повторно подать `55` | Возвращает исходный тикет. В журнале 3 намерения по порядку, включая один `"Done"`. |

На реальном стенде дополнительно проверяется частый кейс, когда пользователь уже получил промпт до старта handoff; принятые события, зафиксированные переходы и реальные HTTP-вызовы считаются раздельно. Для [`A4`](#a4) сначала версионируются ключ партиции и формат квитанций: два шлюза, два диалога с ID `1`, два продюсера с ID `1` в одной комнате, рестарт шлюза не превращает ретрай в новую команду.

<a id="cluster-disk"></a>

### План вывода `S6` на три реальных процесса (Реализовано в `relega-cluster-net`)

Публичное API протокола остаётся синхронным Sans-I/O; драйвер владеет сетью, таймерами и диском. SQLite ([`S7`](#s7)) для этого шага не требуется.

- [x] **Этап 1. Формат данных:** версионирован образ реплики и пакеты (`crates/cluster/src/codec.rs`, IEEE CRC32), отделена версия протокола от версии состояния агента (`s6_disk_and_quorum.rs`).
- [x] **Этап 2. Один реальный диск:** реализован `DiskReplicaStore` с `fsync` и `DiskCrashPoint` краш-матрицей на реальных OS-процессах (`crates/cluster-net/src/disk.rs`, `s6_disk_and_quorum.rs`).
- [x] **Этап 3. Три процесса по TCP + mTLS:** реализованы версионированные фреймы поверх TCP+mTLS (`wire.rs`, `tls.rs`, `node.rs`), восстановление через sync + `BackgroundBarrier` (`s6_disk_and_quorum.rs`, `r5_r6_network_and_handoff.rs`).
- [x] **Этап 4. Восстановление под нагрузкой:** ограничен приём с резервом под завершение ходов и управляющие команды; отстающая реплика догоняет кворум без блокировки других чатов (`s6_disk_and_quorum.rs`).

**Выход `S6`:** успех приёма означает кворумный коммит с результатом `Admitted(seq)`; применённый отказ тоже занимает слот; таймаут ожидания кворума даёт вызывающему `Unknown` до разрешения по исходному ID.

<a id="cluster-owners"></a>

### План вывода `R5` (P2P-сеть и единый владелец — Реализовано в `relega-cluster-net`)

- [x] **Шаг 1. Согласование ключа:** стабильное пространство имён, кодирование и версионирование правила ключа (`ChatKey`, `r5_r6_network_and_handoff.rs`, `examples/webrooms`).
- [x] **Шаг 2. Обнаружение пиров (SWIM + mTLS):** валидация фреймов до аллокации, проверка CN сертификата, SWIM-обнаружение, отказ чужим кластерам/версиям/дублям ID (`wire.rs`, `tls.rs`, `placement.rs`, `r5_r6_network_and_handoff.rs`).
- [x] **Шаг 3. Назначение владельца (HRW + `Claim`):** SHA-256 HRW-размещение, конкурентные первые сообщения через `B` и `C` коммитят один `Claim`, изолированный `A` не получает прав на ход (`r5_r6_network_and_handoff.rs`).
- [x] **Шаг 4. Разделение ролей воркера и голосующей реплики:** поддержаны `Probe::Pong` неголосующего воркера и фенсинг устаревшей аренды с новым `boot_id` (`probes.rs`, `node.rs`, `r5_r6_network_and_handoff.rs`).

<a id="cluster-formal"></a>

### Формальная верификация и тесты распределённых систем (`TLA+`, `DST`, `BFS`, `Jepsen`)

Реализовано и воспроизводится через `cargo relega tla` и `cargo relega test cluster`:

- [x] **Формальные спецификации TLA+ / TLC:** [`specs/tla/RelegaConsensus.tla`](../specs/tla/RelegaConsensus.tla) (81.3M состояний single-slot + 15.1M multi-slot, 0 ошибок), [`specs/tla/RelegaOwnershipHandoff.tla`](../specs/tla/RelegaOwnershipHandoff.tla) (69.6K состояний, 0 ошибок) и [`specs/tla/RelegaReconfigCompaction.tla`](../specs/tla/RelegaReconfigCompaction.tla) (8.82M состояний across `3->3` / `3->5` / `5->3`, `MaxSlot=3`, `MaxBallot=2`, 0 ошибок) проверяют Agreement, LogConsistency, MonotonicBallot, PersistedVoteIntegrity, AtMostOneOwner, EpochMonotonicity, SequenceContiguity, AtMostOneDelivery, StaleEpochSafety, Joint Consensus `Reconfigure` (`3->3`/`3->5`/`5->3`) и безопасность компакции/`InstallSnapshot`; автоматизация в [`xtask/src/tla.rs`](../xtask/src/tla.rs).
- [x] **Deterministic Simulation Testing (DST) и Exhaustive BFS Model Checker:** [`crates/cluster/tests/dst_chaos.rs`](../crates/cluster/tests/dst_chaos.rs) — 64-seed симуляция асимметричных/серых разделений, потерь/дублей/переупорядочивания пакетов, отказов диска и рестартов с 6-инвариантным оракулом на каждом шаге; плюс Stateright-стиль полный обход BFS по настоящему `Replica::step`.
- [x] **Jepsen Wing–Gong Linearizability, Trace Refinement, Gray Partitions и Fuzzing:** [`crates/cluster-net/tests/distributed_verification.rs`](../crates/cluster-net/tests/distributed_verification.rs) — точный Wing–Gong солвер на живом 3-узловом TCP+mTLS кластере под активным Nemesis (плюс негативный контроль stale-read), валидатор рефайнмента трасс TLA+, нетранзитивные серые разделения (`1<->2<->3` при обрыве `1`/`3`), а также побайтовый bit-flip/truncation фаззинг дискового CRC32 и сетевого парсера.

<a id="cluster-handoff"></a>

### План вывода `R6` (живой handoff и матрица сбоев на 3 машинах)

Сначала без чат-адаптера прогоняется потоковый тест: добавить `a` в поток 1 на `A`, принять `b` во время handoff (с потерей ack и ретраем того же event ID), добавить `c` на `B` и параллельно `x` в поток 2 на `A` -> итог строго `abc` и `x`. Затем повторяется [регистрация](#registration) с отдельной проверкой доставки ответов.

| Сценарий сбоя на 3 машинах | Критерий приёмки |
| --- | --- |
| Плановый handoff `A -> B` | После `Drain` активный ход завершается, новые события продолжают приниматься; `B` проверяет ключ, схему и `done`; после `Activate` продолжает со следующего `seq`; другой актор остаётся на `A`. |
| `B` не декодирует версию схемы | `Abort` возвращает права `A` в новой эпохе; опоздавшее подтверждение от `B` не действует даже при следующей попытке handoff. |
| Потеря ответа на `Activate` | Состояние сверяется по журналу; `A` не возобновляет работу по одному таймауту; после `A -> B -> A` старая аренда `A` остаётся недействительной. |
| Краш владельца посреди хода | Если `Finish` коммитится раньше, преемник пропускает ход; если `Recover` раньше, повторяет вход, а опоздавший `Finish` отклоняется; в обоих случаях ровно один переход. |
| Ошибка хендлера на живом узле | `Fail`, исчерпание ретраев и инспекция сбоя; событие остаётся в голове очереди этого актора; остальные акторы доступны. |
| Сервер принял `sendMessage`, ответ потерян | В логе отправок одно намерение со статусом `Unknown`; рестарт отправителя и смена владельца не пересылают сообщение автоматически. |

### Проверка Telegram-ингресса в кластере

Реализовано в отдельном опциональном крейте [`crates/cluster-telegram`](../crates/cluster-telegram/README.md) (без протекания Telegram-типов в `relega-cluster-net`, проверяется `xtask/src/graph.rs`) и подтверждено в [`cluster_telegram.rs`](../crates/cluster-telegram/tests/cluster_telegram.rs):

- [x] **Кластерный Webhook (`R4` + `S6`):** `ClusterWebhookIngress` (`AckBoundary::ClusterLogged`, запрет webhook reply независимо от порядка билдера) проверен по реальному TCP (`401` с нулевым чтением тела, `400`, `413`, `503` до коммита, реальная потеря ответа на `A` с повтором через `B` -> `200` с тем же `seq`, `200` для дубля при полной очереди и после завершения хода, `503` при потере кворума/конфликте/остановке, `/healthz` по живому здоровью кластера); все исходящие вызовы идут строго через журнал намерений (`ClusterTelegramWorker` + `TelegramBotApiReceiver` с `supports_dedup() == false` и `Unknown`-сверкой).
- [x] **Кластерный Polling (`R2` + `S6`):** `ClusterPollingIngress` + `Polling::cluster_ingress` (проверено поверх реального loopback TCP HTTP Bot API сервера через `Polling::new`) владеет курсором бота, использует канонический ключ блокировки ингресса, не назначает владельцев чатов (`Command::Claim` не вызывается), корректно обрабатывает `Unknown`, меньший `update_id` после простоя и терминальный `Halted`; на батче `[41, 43, 44]` задержка приёма `43`, рестарт без старого `offset`, обнаружение тикетов `41`/`44` и приём `43` переводят следующий `offset` на `45`.

<a id="cluster-load"></a>

### После `R6`: нагрузочный эксперимент, авто-миграция, `Reconfigure` и компакция

**Статус:** Реализовано и замерено ([`automigrate.rs`](../crates/cluster-net/src/automigrate.rs), [`automigration_and_load.rs`](../crates/cluster-net/tests/automigration_and_load.rs), [`post_r6_bench.rs`](../crates/cluster-net/tests/post_r6_bench.rs), [`reconfig_and_compaction.rs`](../crates/cluster-net/tests/reconfig_and_compaction.rs), [ADR](decisions/accepted/architecture/cluster-reconfig-compaction.md)). Контроллер `AutoMigrationController` выключен по умолчанию (`enabled: false`), до явного включения handoff остаётся ручным или при graceful drain.

На [профиле нагрузки `T2`](#t2) (`20 000` реальных `relega_core::Actor`-почтовых ящиков, `1 000` активных чатов × 5 ходов за `81.69 ms`, ожидание `p50/p95/p99 = 57.47 / 69.40 / 70.34 ms`, пиковая глубина очереди `3 854`, задачи `20 000 -> 1 000 -> 0`, RSS `60 320 -> 66 560 KiB`) добавлен тяжёлый видео-чат и воспроизведены замеры (`cargo relega bench`, `--release`, macOS aarch64):
- [x] **Ожидание в очереди (`p50`/`p95`/`p99`), память, нагрузка узла и отделение внешнего сервиса:** на общем узле с тяжёлым CPU (`331.3 ms`, загрузка `99%`, RSS `67 360 KiB`) тяжёлый чат ждёт `166.11 / 290.13 / 290.13 ms`, а соседние чаты растут до `168.44 / 313.34 / 326.84 ms`; при ожидании внешнего API (`ExtIO 200.0 ms`, `CPU 15.1 ms / 7%`) соседние чаты остаются на `0.02 / 0.26 / 0.28 ms` и авто-миграция не срабатывает; на выделенном потоке ОС (`CPU 287.8 ms / 98%`, RSS `67 504 KiB`) соседние чаты держатся на `0.01 / 0.04 / 0.06 ms`; в отдельном процессе ОС по TCP+mTLS (`1 306.71 ms`, Child Heavy `589.28 / 944.32 / 944.32 ms`, `CPU 212.94 ms`, Child RSS `8 160 KiB`) соседние чаты родителя показывают `0.01 / 0.05 / 0.52 ms` (Parent RSS `79 248 KiB`).
- [x] **Живая миграция (всплеск против устойчивой перегрузки):** короткий всплеск в 1 реальный ход даёт `NotTriggered(Idle)` без миграции; при устойчивой CPU-перегрузке чат переезжает на `node 4` со снапшотом `65 536 B`, `Drain -> Activate = 1 169.56 ms`, `Drain -> first Begin = 1 450.97 ms`, за окно переноса без потерь и переупорядочивания принято `3` события (`Outcome::Admitted`), а ожидание соседних чатов падает с `88.12 / 156.68 / 164.17 ms` до `0.02 / 1.98 / 4.48 ms`.
- [x] **Защитные механизмы авто-миграции:** проверены отказ всех кандидатов без `Drain` (`CandidateRefused`), привязанное к пиру и ключу резервирование ёмкости (`ReserveHandoff` / `VerifyReservation` / `ReleaseHandoff`) с авторитетным `boot_id` кандидата, откат `Command::Abort` при несовместимости схемы и при рестарте/отказе кандидата с сохранением событий во время handoff, реальный HRW-возврат на домашний узел (`rank_candidates`) после окна спокойствия, запрет параллельных миграций на уровне чата и узла, `queue_wait`/`max_snapshot_bytes`/`select_heavy_chat` и `cooldown` (`automigration_and_load.rs`).
- [x] **Смена состава реплик (`Reconfigure`) и компакция консенсус-лога:** реализован двухкоммитный Joint Consensus (`Single(old) -> Joint{old,new} -> Single(new)` для `3->3`, `3->5`, `5->3`, с живой проверкой `"not_voter"` и переключением воркеров через SWIM-обновления по шардам, блокировкой/рестартом в `Joint` и отказом при потере старого большинства) и отдельная компакция лога с аутентифицированным чанкованным `InstallSnapshot` поверх TCP+mTLS (отклонение поддельных снапшотов от воркеров и выбывших узлов, сохранение метаданных голосования `counter`/`promised`/`accepted`, активных тикетов, эпох, очередей и outbox); проверено TLC (`RelegaReconfigCompaction.tla`, 8.82M состояний across `3->3`/`3->5`/`5->3`, `MaxSlot=3`, `MaxBallot=2`) и реальными дисковыми краш-тестами (`reconfig_and_compaction.rs`).

---

<a id="track-esp32"></a>

## 13. Трек H. Встраиваемые устройства и ESP32 (`H0`-`H5`)

Источник: [docs/roadmap/esp32.md](roadmap/esp32.md) · ADR: [esp32.md](decisions/accepted/architecture/esp32.md) · Сборка: [README](../README.md#building-for-esp32)

<a id="esp32-roles"></a>

### Роли владения решением на устройстве

Перед выбором транспорта назначается ровно один владелец для каждого адреса (избегать двух независимых писателей в один счётчик при разрыве связи; голосующий узел кластера на плате не требуется).

| Роль | Пока нет сети | При восстановлении связи |
| --- | --- | --- |
| **Standalone** | Плата владеет комнатой; локальный сенсор или UART подаёт команды в пределах ёмкости. | Сеть не нужна; переживание сброса требует [flash-хранилища](#flash). |
| **Edge** | Плата владеет локальным счётом и пишет факт для удалённой проекции; полный outbox блокирует новые визиты. | Повторная отправка фактов с исходными ID; сервер дедуплицирует и подтверждает каждый применённый факт. |
| **Remote** | Сервер владеет комнатой; плата буферизует ограниченный запрос и показывает его как ожидающий. | Повтор той же команды и получение квитанции сервера до отображения подтверждённого визита. |

<a id="h0"></a>

### H0. Хост-тесты и кросс-компиляция

**Статус:** Реализовано (host и RISC-V; Xtensa проверяется в CI) · **Зависимости:** [`A1`](#a1) · **Код:** [`examples/room/examples/device.rs`](../examples/room/examples/device.rs), [`examples/esp32.rs`](../examples/esp32.rs), [`.cargo/config.toml`](../.cargo/config.toml)

`relega-room` работает в `no_std` с `alloc`. Кросс-сборка библиотек и `relega-cluster` проверяет совместимость с таргетом, но не доказывает работу прошивки на физическом чипе.

| Плата | Таргет | Комната и устройство | Telegram status bot |
| --- | --- | --- | --- |
| ESP32-C3 | `riscv32imc-unknown-none-elf` | `cargo room-c3` | `cargo esp32c3` |
| ESP32-C6 | `riscv32imac-unknown-none-elf` | `cargo room-c6` | `cargo esp32c6` |
| Classic ESP32 (Xtensa CI) | `xtensa-esp32-none-elf` | `cargo +esp room-esp32` | `cargo +esp esp32` |

**Критерии приёмки (AC):**
- [x] **AC-H0.1 (Хост-тесты и сборка без `std`):** Проходят `cargo relega test agents` и `cargo test --locked -p relega --no-default-features --example esp32`.
- [x] **AC-H0.2 (Кросс-компиляция всех трёх таргетов):** В CI собираются `relega-room`, `esp32`, `relega-cluster`, `relega-core --no-default-features --features cbor` и `relega-device` для ESP32-C3, ESP32-C6 и Classic ESP32 (Xtensa `-Zbuild-std=core,alloc`).

<a id="h1"></a>

### H1. Выполнение на плате без сети

**Статус:** Запланировано · **Зависимости:** [`H0`](#h0)

Стартует с одной доступной платы; фиксируются модель, RAM, PSRAM, тулчейн, команды сборки и прошивки; результаты после холодного старта сверяются с хост-тестами (замеры распространяются только на проверенную плату).

**Критерии приёмки (AC):**
- [ ] **AC-H1.1 (Текстовая сцена и полная очередь ответов):** Подать `/name`, имя, `/visit` и `yes` в `on_text`; насытить очередь ответов на одном ходе и проверить, что неудавшаяся постановка сохраняет прежний шаг, а повтор при свободной ёмкости завершает переход.
- [ ] **AC-H1.2 (Сенсорные события `on_arrival`):** Подать ID `42` со значением `3` дважды -> один ожидающий факт и итог `3`; подтвердить его, затем подать ID `45` со значением `2` -> итог `5` совпадает с [симуляцией](../examples/room/tests/replication.rs).
- [ ] **AC-H1.3 (Офлайн Telegram `status_bot`):** Подать записанные обновления через тестовый транспорт без Wi-Fi и токена: только `/status` из настроенного чата выдаёт `ESP32 online`.
- [ ] **AC-H1.4 (Замеры ресурсов):** Зафиксированы размер бинарника, расход стека и пиковый heap для каждого пути.

<a id="h2"></a>

### H2. HTTPS для запросов Bot API с платы

**Статус:** Запланировано · **Зависимости:** [`H0`](#h0) (можно параллельно с `H1`)

Реализация [`Transport::post_json`](../crates/client/src/lib.rs) в проекте прошивки; если сетевой стек даёт только локальные `Future` (не `Send`/`Sync`), проверяется обмен через ограниченную очередь с одной сетевой задачей.

**Критерии приёмки (AC):**
- [ ] **AC-H2.1 (Сценарии `C2` на тестовом стенде):** `getMe` парсит успешный ответ; ошибки Telegram с `retry_after`, обрывы соединения и невалидные сертификаты различаются; токен не попадает в логи и тексты ошибок.
- [ ] **AC-H2.2 (Жёсткий лимит тела ответа):** Задан лимит байт: проверены тело ровно в лимит и на 1 байт больше (включая ответ без `Content-Length`). Превышение останавливает чтение, возвращает ошибку и освобождает буфер; следующий запрос проходит.
- [ ] **AC-H2.3 (Реальный Wi-Fi + HTTPS поверх `H1`):** `getMe` выполнен с платы по Wi-Fi/HTTPS; пиковая память во время TLS-рукопожатия и парсинга сравнена с офлайн-замерами `H1`.

<a id="h3"></a>

### H3. Команды Telegram и восстановление Wi-Fi на плате

**Статус:** Запланировано · **Зависимости:** [`H1`](#h1), [`H2`](#h2)

Отдельный тестовый бот; плата опрашивает его через `GetUpdates::new().limit(1)`, прогоняет через `dispatch` и отвечает `SendMessage` по правилам ошибок и ретраев [`C5`](#c5).

**Критерии приёмки (AC):**
- [ ] **AC-H3.1 (Фильтрация и сдвиг `offset`):** Разрешённый чат получает один ответ `ESP32 online`; другие команды и чужие чаты не получают ответа; после обработки или пропуска следующий запрос шлёт `offset = update_id + 1`.
- [ ] **AC-H3.2 (Обрыв Wi-Fi посреди поллинга):** При потере Wi-Fi поллинг повторяет `getUpdates` с тем же `offset`; после возврата связи новая команда получает ответ без перезагрузки платы.
- [ ] **AC-H3.3 (Потеря ответа на `sendMessage`):** Стенд принимает `sendMessage` и рвёт соединение до ответа: фиксируется неопределённый исход, проверяется число реальных отправок, а повтор того же `update_id` в пределах одной загрузки не вызывает второй отправки.
- [ ] **AC-H3.4 (Воспроизводимость по каждой плате):** Опубликованы команды воспроизведения и замеры памяти для каждой проверенной платы (результаты одной платы не переносятся на другие).

<a id="h4"></a>

### H4. WebSocket-клиент на плате и восстановление после потери питания

**Статус:** Частично (двухслотовый `FlashStore` проверен на хосте в [`crates/device/src/flash.rs`](../crates/device/src/flash.rs) и кросс-собирается под ESP32-C3/C6/Xtensa; SDK-адаптер WebSocket на плате и аппаратные тесты обрыва питания открыты) · **Зависимости:** [`H1`](#h1)

SDK-адаптер на плате для WebSocket-рукопожатия, фрейминга, реконнектов и ограниченного I/O (отдельно от поллинга Telegram).

**Критерии приёмки (AC):**
- [ ] **AC-H4.1 (Фрейминг и защита памяти):** Подключение к тестовому серверу; декодирование целых и фрагментированных текстовых фреймов; отклонение слишком больших сообщений до `on_text`; медленный писатель не растит очередь бесконечно.
- [ ] **AC-H4.2 (Реконнект во время подтверждения):** Разрыв сети посреди подтверждения имени при живом акторе, переподключение и завершение формы без добавления лишнего визита.
- [ ] **AC-H4.3 (Связка с flash и [`MSG4`](#msg4)/[`A4`](#a4)):** Проверка [ограниченного flash-хранилища](#flash) на сенсорном пути независимо от жизни сокета; разрыв после серверного коммита удалённой команды до получения ответа устройством и продолжение с тем же ID по протоколу `A4`.

<a id="flash"></a>

#### Подзадача `H4`/`H5`: Ограниченное восстановление с flash (Bounded flash recovery)

**Статус:** Частично (`#![no_std]` `FlashStore` с чередованием двух слотов и CRC32 проверен на хосте в [`crates/device/src/flash.rs`](../crates/device/src/flash.rs) и [`mqtt5_and_cross_version.rs`](../crates/device/tests/mqtt5_and_cross_version.rs); физические тесты обрыва питания на плате открыты). Долговечная обёртка вокруг чистого решения для 1 адреса, 1 продюсера и 1 ожидающего факта (у RAM-сущности `Entity` нет восстановления).

- [ ] **AC-FLASH.1 (Формат и бюджет записи):** Ограничены размер закодированной записи, число flash-страниц и частота записей. Хранятся версия схемы, поколение, адрес, идентичность продюсера и верхняя граница ID, состояние агрегата, последняя команда и исход (включая отказ), ожидающий выход со стабильным ID. Remote-продюсер пишет ID и запрос вместе до отправки; ID никогда не переиспользуется после ребута или переполнения.
- [ ] **AC-FLASH.2 (Чередование слотов с контрольной суммой):** Полное поколение с чексуммой пишется в неактивный слот и проверяется до подтверждения локального коммита, не трогая предыдущий валидный слот (на ESP-IDF: ограниченный blob на слот и явный NVS commit без опоры на атомарность между ключами; на bare-metal собственный драйвер и схема стирания).
- [ ] **AC-FLASH.3 (Восстановление и защита от сброса):** Поднимается новейшее целое поколение; оборванная запись отличима от новой несовместимой схемы; при неподдерживаемой версии или невосстановимом повреждении устройство останавливается, никогда не обнуляя уже настроенный счётчик молча. Снятие ожидающего выхода фиксируется только после совпадающего прикладного ack.
- [ ] **AC-FLASH.4 (Тесты обрыва питания):** Отключение питания до, во время и после каждой записи (включая снятие выхода): повтор визита даёт 1 инкремент, стабильную квитанцию и не теряет неподтверждённый факт. Проверены полная партиция, битая запись и просроченный ID; опубликованы пиковые байты, число записей/стираний на визит, время восстановления и поведение по каждой плате.

<a id="h5"></a>

### H5. MQTT 5 и восстановление после разрыва

**Статус:** Частично (`#![no_std]` Sans-I/O движок MQTT 5 QoS 1 и `FlashStore` реализованы и проверены на хосте в [`crates/device/src/mqtt5.rs`](../crates/device/src/mqtt5.rs) и [`mqtt5_and_cross_version.rs`](../crates/device/tests/mqtt5_and_cross_version.rs) с кросс-сборкой под ESP32-C3/C6/Xtensa; аппаратный прогон на плате открыт) · **Зависимости:** [`H1`](#h1), [Bounded flash recovery](#flash), [`MSG4`](#msg4) (сертифицирует профиль MQTT на железе)

Тестирует Edge-издателя и Remote-продюсера команд через брокер и прикладного получателя (MQTT и SDK платы остаются вне ядра).

**Критерии приёмки (AC):**
- [ ] **AC-H5.1 (Авторизация, квоты и QoS 0):** Аутентифицированное устройство привязано к разрешённым адресам и топикам; ограничены размер пакета, in-flight сообщения и офлайн-хранилище; лишние команды отклоняются до приёма; QoS 0 используется только для одноразовых сигналов (например, текущая температура).
- [ ] **AC-H5.2 (MQTT 5 QoS 1: `PUBACK` против прикладного ack):** `PUBACK` подтверждает только хоп до брокера; выход удерживается до совпадающего [прикладного подтверждения](messaging.md#acknowledgments) о коммите получателя; исходный прикладной ID сохраняется поверх новых MQTT packet ID и соединений.
- [ ] **AC-H5.3 (Потеря сессии брокера, ребут и потеря app ack):** Разрыв после `PUBACK` при офлайн-получателе, истечение сессии брокера и ESP-MQTT outbox, перезагрузка и восстановление с flash; отдельно потеря прикладного ack после коммита: оба кейса сходятся ровно к одному применённому визиту в окне дедупликации получателя.
- [ ] **AC-H5.4 (Конфликт, устаревшие ack и трассы в [`T2`](#t2)):** Изменённый payload под тем же ID отклоняется; устаревшие и чужие ack игнорируются; после удаления квитанции получателем требуется сверка до выдачи новой команды. Трассы брокера, состояние получателя и замеры платы включены в `T2`.

---

<a id="track-dialogs"></a>

## 14. Трек D. Сцены, персистентные флоу и диалоги (`D1`-`D5`)

Источник: [docs/roadmap/dialogs.md](roadmap/dialogs.md) · Код: [`crates/core/src/scene.rs`](../crates/core/src/scene.rs), [`tests/scenes.rs`](../tests/scenes.rs)

### Выбор механизма

| Потребность автора бота | Абстракция | После остановки процесса |
| --- | --- | --- |
| Собрать имя, фото или один ответ на промпт | Типизированная сцена и короткий `wait` ([`D1`](#d1)) | In-memory `wait` теряется; явно сохранённые поля сессии восстанавливаются по [`S2`](#s2). |
| Вернуться через день, исправить прежний ответ, продолжить с другого устройства | `Flow` с историей, данными, типом ожидания и версией ([`D2`](#d2)) | Шаг восстанавливается из хранилища; рестарт не повторяет прошлые эффекты. |
| Редактировать одно живое меню, календарь, вложенную форму адреса | `Dialog` поверх персистентного `Flow` ([`D4`](#d4)) | Восстанавливаются окно, ID живого сообщения, стек дочерних форм и выборы виджетов. |

Общий принцип всех трёх уровней: обработка одного обновления завершается решением о следующем состоянии, после чего актор освобождает очередь; на диск пишутся только данные и стабильные идентификаторы (замыкания и приостановленные `Future` никогда не сериализуются).

<a id="d1"></a>

### D1. Сцены и ожидание следующего события (`wait`)

**Статус:** Реализовано (`M2`) · **Зависимости:** [`A1`](#a1), [`R1`](#r1) (`P1`, `P2` для Telegram) · **Код:** [`scene.rs`](../crates/core/src/scene.rs), [`wait.rs`](../crates/core/src/wait.rs), [`wait_choice.rs`](../src/wait_choice.rs), [`registry.rs`](../crates/tokio/src/registry.rs), [`d1_waits.rs`](../crates/tokio/tests/d1_waits.rs), [`scenes.rs`](../tests/scenes.rs)

Сохраняются оба способа работы с `impl_scene!`: чистый `step` для правил перехода и роутер этапов для асинхронных эффектов и middleware.

**Критерии приёмки (AC):**
- [x] **AC-D1.1 (Derive и семантика переходов):** `#[derive(Scene)]` создаёт компактный ключ шага без клонирования данных и без требования `Clone` на всю сессию. `Stay` оставляет шаг, `Go` фиксирует переход после успешного эффекта, `Pass` передаёт событие дальше; упавший или отменённый эффект не фиксирует шаг; команды из других веток доступны.
- [x] **AC-D1.2 (Библиотека переиспользуемых `wait`):** Ожидания для любого события, одной команды или списка команд, текста и шаблона, сообщения, колбэка, фото, аудио, видео, голоса, числа (обе границы включительно), email, выбора из вариантов (возвращает доменное значение) и пользовательского предиката. Неверный индекс, неверный тип или провал фильтра оставляют ожидание активным. Проверены `--no-default-features`, исключение `edited_message`, исключение команд из `wait_message()` и `filter`/`filter_map`.
- [x] **AC-D1.3 (Политика промахов `miss policy`):** Опциональный обработчик возвращает подсказку; без него неожиданный обычный ввод остаётся необработанным. Команды, `shipping_query` и `pre_checkout_query` проходят в роутер без сброса ожидания, если само ожидание их не поглотило; ожидание сохраняется при `turn_timeout`/панике/отмене проброшенной команды. Отличие от обычного `Pass` в открытой сцене сохранено.
- [x] **AC-D1.4 (Конкурентное разрешение гонок):** Ответ, уже стоящий в очереди за командой, принимается без потери. Одновременные таймаут, отмена внутри хендлера, внешняя отмена по ключу и ответ разрешаются одним владельцем. Поздний таймер предыдущей попытки не отменяет новую; вытесненный `wait` не воскресает; цепочки `wait` сохраняются под `map_error`, таймеры безопасны к переполнению, `cancel_wait` не блокируется на полной очереди.
- [x] **AC-D1.5 (Запрет блокирующего `wait_text().await`):** Любая форма `wait_text().await`, блокирующая актору приём следующего события, отвергается. Доказательство: тест без таймера ожидания успеха отправляет два сообщения подряд и фиксирует два завершённых хода (`d1_waits.rs`).

<a id="d2"></a>

### D2. Персистентный `Flow`

**Статус:** Реализовано (`M4`) · **Зависимости:** [`S1`](#s1), [`S2`](#s2), [`P1`](#p1) (`S3` для проверки записей бронирования) · **Код:** [`crates/flow`](../crates/flow/README.md), [`macros/src/lib.rs`](../crates/macros/src/lib.rs), [`d2_flow.rs`](../crates/flow/tests/d2_flow.rs), [`examples/restaurant`](../examples/restaurant/README.md), [`restaurant_m4_acceptance.rs`](../examples/restaurant/tests/restaurant_m4_acceptance.rs)

Первый пример: регистрация ресторана и подтверждение бронирования. Дисковые имена шагов задаются независимо от имён вариантов Rust-enum (`#[derive(FlowStep)]`). In-memory хранилища остаются доступными для коротких флоу и тестов.

**Критерии приёмки (AC):**
- [x] **AC-D2.1 (Модель инстанса и кодек):** Инстанс хранит имя флоу, ключ бота и сессии, версию схемы, шаг, данные формы, временные данные шага (scratch), историю, стек вызовов, тип ожидания, токен попытки, метки `created_at`/`updated_at` и срок истечения. Round-trip сохраняет и заполненные поля, и незавершённый ввод; новая несовместимая версия никогда не читается частично.
- [x] **AC-D2.2 (Жизненный цикл ожидания и валидация):** Проверены начальные данные, повторное ожидание на шаге (очищает прошлый ответ), переход с данными, текстовые промпты и автопродолжающиеся сообщения. Текст не пробуждает ожидание колбэка; дубль доставки одного ответа не делает два перехода. Доступны фильтр, валидация, счётчик попыток и подсказка.
- [x] **AC-D2.3 (Навигация и история):** `next`, запись истории, `reset_to` (чистит историю, стек и scratch), `back`, завершение с результатом, `cancel` и `exit`. Условные ветки не засоряют историю; `back` на пустой истории даёт документированный результат без ошибки индекса.
- [x] **AC-D2.4 (Два дедлайна как в Telega):** Истечение наступает при `now - created_at > ttl` ИЛИ `now > wait_timeout_at` (строгое `>` и `ttl_ms` соблюдены и в `FlowEngine`, и в `DurableFlowDriver`). Проверены оба порядка дедлайнов, точное равенство, `+1 мс` и безлимитные настройки. Активность не продлевает общий TTL; запись сохраняется после логического истечения, чтобы смог отработать `on_timeout`.
- [x] **AC-D2.5 (Ошибки и порядок удаления):** Обработка ошибки шага, отмена с сообщением пользователю, фоллбэк на глобальный обработчик. При завершении, отмене, выходе и истечении активный инстанс удаляется CAS-фенсированным удалением ДО вызова терминального хука; `on_exit` гарантируется при ошибке хука, `KeepWaiting` не клинит `wait_kind: None`, сбой хука виден и не воскрешает форму.
- [x] **AC-D2.6 (Доменный коммит до `on_complete`):** На шаге `confirm` профиль, бронь или долговечное намерение пишутся под уникальным ключом [`S3`](#s3) ДО возврата решения о завершении (гарантия единственной брони не зависит от `on_complete`). Проверены краши до коммита, после коммита, после удаления формы и до отправки уведомления в [сценарии ресторана](#restaurant) (`restaurant_m4_acceptance.rs`).
- [x] **AC-D2.7 (Гонка подтверждения и таймера с [`MSG5`](#msg5)):** Гонка `confirm` против таймаута с рестартом между выигрышным коммитом и проигравшей доставкой: сверка инстанса и токена попытки не даёт позднему таймауту отменить новое ожидание; `relega.flow.install.v1` восстанавливается в `process_next`; ретрай выигравшего подтверждения с тем же ID команды возвращает записанный исход без двойной брони.

<a id="d3"></a>

### D3. Несколько флоу, композиция и навигация

**Статус:** Реализовано (`M4`) · **Зависимости:** [`D2`](#d2), [`P2`](#p2), [`P6`](#p6) · **Код:** [`registry.rs`](../crates/flow/src/registry.rs), [`compose.rs`](../crates/flow/src/compose.rs), [`engine.rs`](../crates/flow/src/engine.rs), [`d3_multiflow.rs`](../crates/flow/tests/d3_multiflow.rs)

**Критерии приёмки (AC):**
- [x] **AC-D3.1 (Управление инстансами):** Старт по команде, матчеру или явно из другого хендлера (неизвестное имя даёт ошибку); отмена конкретного инстанса, всех инстансов пользователя, обновление активного флоу из фоновой задачи; явная политика повторного входа и старта с начальными данными.
- [x] **AC-D3.2 (Разрешение конфликтов ожиданий):** Из двух подходящих ожиданий одного пользователя побеждает самое недавно обновлённое; при равенстве детерминированный тайбрейк по имени. Истёкший кандидат очищается и уступает следующему. Проверены колбэк с префиксом, чужой колбэк и кнопка завершённого флоу; одно обновление потребляется не более чем одним флоу.
- [x] **AC-D3.3 (Порядок подключения):** Сравнение обоих порядков подключения обработчика фото и правила автопродолжения. Неактивный флоу не перехватывает фото; при двух активных правилах работает порядок [`P2`](#p2); подключение соседнего флоу не меняет фильтр другого.
- [x] **AC-D3.4 (Композиция, middleware и хуки):** Бинарное и множественное ветвление, последовательная и условная композиция, глобальное и пошаговое middleware, enter/exit хуки флоу и шага дают ожидаемый след. Переход в ожидание не вызывает step-exit хук. Запуск короткого `wait` внутри персистентного шага диагностируется как ошибка.
- [x] **AC-D3.5 (Вложенные subflow):** Вызов подфлоу с возвратом результата, встраивание шагов в своём пространстве имён и маппинг данных родителя. Остановка процесса на дочернем шаге и рестарт возвращают результат ждущему родителю ровно один раз.
- [x] **AC-D3.6 (Fork/Join и декларации графа):** Ветви fork/join выполняются в объявленном порядке (паритет Telega), join продолжается после завершения всех ветвей. Декларации переходов для графа [`T3`](#t3) валидируют существование целей и не влияют на исполнение.

<a id="d4"></a>

### D4. Окна и одно живое сообщение (`Dialog`)

**Статус:** Реализовано (`M4`) · **Зависимости:** [`D2`](#d2), [`D3`](#d3), [`P5`](#p5), [`P6`](#p6) · **Код:** [`crates/flow/src/dialog/`](../crates/flow/src/dialog/mod.rs), [`d4_dialog.rs`](../crates/flow/tests/d4_dialog.rs), [`examples/restaurant`](../examples/restaurant/README.md)

Внешняя загрузка данных, чистый `render(state, data, locale)` и исполнение эффектов разделены для снапшот-тестирования экранов без Telegram. Обязательная ревизия `@<rev>` в `callback_data` защищает от устаревших кликов после правок на месте.

| Событие | Действие | AC по сообщению и состоянию |
| --- | --- | --- |
| Старт / перерисовка | `start / refresh / restart` | `start` сохраняет реальный `message_id`; `refresh` перечитывает внешние данные без сброса формы; `restart` явно сбрасывает. |
| Обновление на месте | `Stay` | Выбор и ошибка валидации видны; история не растёт. |
| Навигация и возврат | `Goto / Back` | Открывает целевой шаг с сохранёнными значениями; `Back` на первом окне не портит состояние. |
| Подтверждение | `Done` | Завершение срабатывает один раз, кнопки убираются, инстанс прекращает принимать ввод. |
| Разовый режим показа | `Shown` | Переопределение действия сильнее настройки окна, а настройка окна сильнее настройки диалога. |

**Дополнительные критерии приёмки (AC):**
- [x] **AC-D4.1 (Ввод, кнопки и сбой загрузчика):** Окно принимает текст, фото, другое сообщение и локацию. Кнопки поддерживают действие, аргумент, URL, WebApp и неактивные подписи; распарсенные аргументы доходят до хендлера. Изменения в БД между двумя рендерами видны на втором кадре; ошибка загрузчика не стирает введённые поля.
- [x] **AC-D4.2 (Режимы показа и переходы медиа):** Проверены `EditLive`, `ResendOnUserMessage` и `AlwaysResend`. `text -> text` редактируется на месте; фото, видео, анимация и документ поддерживают URL и file ID; `media -> media` редактируется там, где Telegram позволяет; `text <-> media` шлёт новое сообщение по профилю Telega. Сбой удаления старого сообщения не оставляет ему права мутировать состояние.
- [x] **AC-D4.3 (Обработка ошибок Telegram API):** `"message is not modified"` считается успешным рендером; `"not found"` и `"can't be edited"` вызывают одну замену новым сообщением; прочие ошибки сохраняют ожидание без цикла пересылок. `webhook reply` обходится для операций, которым нужен `message_id`. При сбое замены фиксируется, какое сообщение осталось активным.
- [x] **AC-D4.4 (Защита от устаревших и чужих кликов):** Проверены чужой пользователь, старое окно, старое сообщение, старая ревизия и закрытый инстанс. Устаревшая кнопка этого диалога получает один локализованный ответ без мутации; чужой префикс проходит дальше. Пользовательский toast/alert подавляет дублирующий автоответ.
- [x] **AC-D4.5 (Параллельные и связанные диалоги):** Два независимых диалога владеют разными сообщениями. Вызов связанного диалога помнит вызывающего и обновляет его при возврате; закрытие второго диалога не ломает сообщение первого.

<a id="d5"></a>

### D5. Виджеты и вложенные диалоги

**Статус:** Реализовано (`M4`) · **Зависимости:** [`D4`](#d4) · **Код:** [`widget.rs`](../crates/flow/src/dialog/widget.rs), [`engine.rs`](../crates/flow/src/dialog/engine.rs), [`d5_widgets_and_subdialogs.rs`](../crates/flow/tests/d5_widgets_and_subdialogs.rs), [`restaurant_m4_acceptance.rs`](../examples/restaurant/tests/restaurant_m4_acceptance.rs)

Проверяется на [сценарии бронирования ресторана](#restaurant) (12 слотов времени страницами по 6, radio, multiselect, вложенная переиспользуемая форма адреса).

**Критерии приёмки (AC):**
- [x] **AC-D5.1 (9 видов виджетов и граничные кейсы):** `pager`, `select`, `radio`, `multiselect` (с `min`, `max` и подтверждением), `paged select`, `group list`, `counter`, `calendar` и кастомный `KeyboardWidget`. Проверены пустые списки, неполная последняя страница, удалённые элементы, повторный выбор, выход счётчика за границы, високосные даты и поддельные payload дней; невозможные действия не меняют данные.
- [x] **AC-D5.2 (Изоляция состояния виджетов):** Начальные значения, чтения, сбросы и восстановление скоупятся по ключу виджета в пространстве имён окна. Два инстанса с одинаковыми именами не делят состояние; повторный вход в дочернюю форму не поднимает старый выбор.
- [x] **AC-D5.3 (Валидация при сборке и рендере):** При сборке отклоняются дубликаты, неизвестное стартовое окно, недостижимые цели, символ `:` в ID и `.` в именах окон/диалогов; статические префиксы проверяются с полным путём вложенности и 4-байтным запасом `@zzz`. Динамические аргументы проверяются при рендере: превышение 64 байт даёт ошибку с именем окна и кнопки.
- [x] **AC-D5.4 (Два уровня вложенности на одном сообщении):** Дочерние уровни разделяют живое сообщение, хранилище и срок жизни родителя. `Done` передаёт типизированный результат обработчику пары `(window, child dialog)`. `Back` на первой странице отменяет только верхний уровень без вызова обработчика результата. Прямые прыжки в чужое пространство имён окон запрещены.
- [x] **AC-D5.5 (Рестарт, цепочки и локализация через [`T3`](#t3)):** Проверены восстановление на втором уровне вложенности, запуск следующей формы из обработчика результата, смена языка, возврат без зарегистрированного обработчика и подавление дублирующего ответа [`P6`](#p6) при toast из дочерней формы. Системные метки, ответы устаревших кнопок и подтверждения выбора локализуются.

---

<a id="track-plugins"></a>

## 15. Трек P. Плагины, события и ответы (`P1`-`P7`)

Источник: [docs/roadmap/plugins.md](roadmap/plugins.md) · ADR: [static-bot](decisions/accepted/architecture/static-bot.md) · Пример: [`admin_feature/admin.rs`](../examples/admin_feature/admin.rs)

`Bot<S, E, D, M>`, `Program`, `Plugin` и `Context` принимают прикладное событие `M` с Telegram-дефолтом `Update`. Для роутера над прикладным событием реализуется [`Routable`](../crates/core/src/router.rs). Telegram-трек валидируется на расширяемом модуле `admin_feature`:

| Вход в `admin_feature` | Что видит пользователь | Что обязано остаться верным |
| --- | --- | --- |
| Текст в группе или от не-админа | Следующий плагин может ответить | Нет проверки прав, аудита группы и индикатора `typing`. |
| Админ без права на медиа | Один отказ | Хендлер не вызван, нет `typing`, следующий плагин не вызван. |
| `/media Summer` и фото | Промпт, затем подтверждение | Альбом принадлежит автору; права и ID коллекции перепроверяются до записи. |
| `/cancel` после отзыва права на медиа | `"Cancelled"` | Админский гард всё ещё работает; право правки коллекции не требуется. |
| Клик по устаревшей кнопке | Короткое уведомление | Ноль очисток; новый запрос остаётся активным. |
| Сбой сервиса прав | Обработчик ошибок получает `Failure` | Доступ запрещён, ошибка в аудите, состояние не изменено. |

<a id="p1"></a>

### P1. Все 29 типов обновлений и целевая адресация ответа

**Статус:** Реализовано (`M1b`) · **Зависимости:** [`C4`](#c4) · **Код:** [`update_info.rs`](../crates/types/src/generated/update_info.rs), [`target.rs`](../crates/types/src/target.rs), [`update.rs`](../crates/core/src/update.rs), [`p1_updates.rs`](../tests/p1_updates.rs)

`UpdateView` разделяет `Initiator`, `SessionKey` и `ReplyTarget`.

**Критерии приёмки (AC):**
- [x] **AC-P1.1 (Все 29 вариантов и краевые JSON):** Для каждого из 29 полей [матрицы обновлений](#parity-updates) есть JSON-фикстура, распознанный вариант, проверка payload и валидной цели ответа. Синтетическое 30-е поле ломает регенерацию без явной обработки. Неизвестные виды идут в `Unknown` с сырым объектом (`future_event.x = 7`), пустое событие даёт ошибку, два известных поля дают ошибку неоднозначности, лишнее поле внутри известного события не ломает декодирование. Проверено на поллинге (`R2`) и на ингрессе вебхуков ([`R4`](#r4), [`r4_webhook.rs`](../crates/axum/tests/r4_webhook.rs)).
- [x] **AC-P1.2 (Автор, чат и чатлесс-события):** Для сообщений приоритет автора `sender_chat -> from -> chat`; для колбэков это нажавший пользователь. И доступные, и недоступные сообщения дают чат. Ключ пользователя на событии без чата не даёт права слать ему личное сообщение. У анонимного опроса нет общего синтетического пользователя между ботами.
- [x] **AC-P1.3 (Топики и business connections):** Обычный reply-тред в группе не выставляет `message_thread_id`; форум-топики, DM-топики и `business_connection_id` пробрасываются везде, где метод принимает параметр (из сообщения, колбэка и фоновой задачи). При обязательной, но неизвестной цели выполняется 0 сетевых вызовов.
- [x] **AC-P1.4 (Парсинг команд и подписей UTF-16):** Команды распознаются по entity `bot_command` на offset 0, даже после другой сущности. Проверены регистр, `@other_bot`, табы, переводы строк, аргументы с эмодзи и битые границы UTF-16. `caption` и её сущности хранятся отдельно от `text`. Сырой `Update` доступен низкоуровневым плагинам.
- [x] **AC-P1.5 (Режимы кнопок Telegram 10.5):** При наличии только `inline_message_id` доступны ответ на колбэк и редактирование inline-сообщения, но `chat_id` для `sendMessage` не выводится из ID автора. Привязка подтверждения к конкретным чату и сообщению отклоняет действие без этой привязки. Повторено с правами и реальными кнопками в [`P6`](#p6).

<a id="p2"></a>

### P2. Роутер как обычный плагин

**Статус:** Реализовано (`M2`) · **Зависимости:** [`P1`](#p1) · **Код:** [`router.rs`](../crates/core/src/router.rs), [`router/message.rs`](../crates/core/src/router/message.rs), [`scene.rs`](../crates/core/src/scene.rs), [`command_args.rs`](../src/command_args.rs), [`p2_p3_routing_middleware.rs`](../tests/p2_p3_routing_middleware.rs), [`tests/dsl/`](../tests/dsl/main.rs), [`compile_fail.rs`](../tests/compile_fail.rs)

Сохраняются `.plugin`, кортежи, `.mount`, `.on`, `.on_result`, `.scope` и `.run_if`; именованные группы и сцены (`#[scene(name = "...")]`, `impl_scene! { Media as "name" { ... } }` с авто-именами этапов `admin_media/ConfirmClear`, `_ => { ... }` и `matcher => ok else err` / `{ Ok => ..., Err => ... }`) показывают выбранный путь, лист и имя хендлера в `RouteMatch`.

**Критерии приёмки (AC):**
- [x] **AC-P2.1 (Порядок объявления против реверса Telega):** Правила выполняются в порядке объявления, побеждает первое совпавшее. Конфликт «широкий текст перед точным совпадением» проверен в обоих порядках; в [руководстве по миграции](migration-from-telega.md) показан перенос широких правил в явный fallback.
- [x] **AC-P2.2 (Вложенные группы и исходы):** Если гард группы пройден, но маршруты не совпали, следующая группа получает исходную сессию. `Pass`, `Handled`, `Set` и `Err` проверены на двух вложенных группах; отказ с ответом терминален.
- [x] **AC-P2.3 (Полный набор матчеров и комбинаторов):** Алиасы команд, exact, prefix, suffix, substring, опциональный regex (`--features regex`), кастомные матчеры; короткозамкнутые `AND`, `OR`, `NOT`. Отдельно проверены allowlist чатов/пользователей, тип чата, топик, reply, forward, auto-forward, spoiler, `via_bot`, медиа, сущности текста и подписи, префикс колбэка и `web_app_data` (позитивные и негативные проверки на всех message-bearing обновлениях).
- [x] **AC-P2.4 (Статическая инъекция и compile-fail):** Хендлеры принимают только объявленные параметры; добавление нового сервиса в другой модуль не меняет код хендлера. Несовпадение события, сессии или ошибки ломает компиляцию на строке регистрации. Разнотипные хендлеры компонуются без `Box<dyn Plugin>` и ручной записи типов цепочки ([`T1`](#t1)). В одном графе сосуществуют прикладное событие и Telegram-событие; перепутанные типы не компилируются.
- [x] **AC-P2.5 (Типизированные аргументы команд как в `telers`):** Экстрактор `FromStr` поверх парсинга сущностей [`P1`](#p1) и zero-allocation `usage_reply`: `/limit 5` передаёт число; `/limit`, `/limit abc` и лишний аргумент отвечают подсказкой без мутации сессии; `/limit@other_bot 5` проходит мимо.

<a id="p3"></a>

### P3. Общее middleware, данные одного обновления и права

**Статус:** Реализовано (`M2`) · **Зависимости:** [`P2`](#p2), [`R1`](#r1) (для раннего отказа) · **Код:** [`scope.rs`](../crates/core/src/scope.rs), [`middleware.rs`](../crates/core/src/middleware.rs), [`rate_limit.rs`](../crates/core/src/rate_limit.rs), [`roles.rs`](../crates/core/src/roles.rs), [`crates/tokio/src/roles.rs`](../crates/tokio/src/roles.rs), [`timeout.rs`](../crates/tokio/src/timeout.rs), [`p2_p3_routing_middleware.rs`](../tests/p2_p3_routing_middleware.rs), [`p3_p4_p7_runtime.rs`](../crates/tokio/tests/p3_p4_p7_runtime.rs) · **Пример:** [`admin.rs`](../examples/admin_feature/admin.rs)

Три раздельных времени жизни: сервисы (на всё приложение), сессия (между сообщениями) и факты проверок (в пределах одного обновления).

**Критерии приёмки (AC):**
- [x] **AC-P3.1 (Ранние фильтры и per-update данные):** До спавна актора, извлечения ключа и загрузки сессии ранние фильтры получают обновление и зависимости; `Stop` обрывает все дальнейшие фильтры и вызовы; закрытый реестр возвращает `RejectReason::Closed` до запуска фильтров. Повторная запись по типизированному ключу оставляет последнее значение; после завершения, отмены или ошибки следующее обновление и соседняя задача не видят прошлых значений.
- [x] **AC-P3.2 (Порядок слоёв и освобождение ресурсов):** Порядок `audit.enter -> permissions -> typing.start -> handler -> typing.stop -> audit.leave`. Если ни один маршрут не совпал, слой не запускается. При ошибке, панике (включая синхронную панику до `Future`) и таймауте индикатор и слот освобождаются; `Next` вызывается не более раза. Поддержаны логирование, фильтрация, обработка ошибок, ограниченный по бакетам rate limiting по отправителю (`max_in_flight`, `max_buckets`) и таймауты.
- [x] **AC-P3.3 (Типобезопасные `Provides<T>` и `Grant<T>`):** Отсутствие `Provides<T>` или `.authorize` перед хендлером с `Grant<T>` даёт локальную ошибку компиляции. `Grant` нельзя сохранить в сессию. После смены коллекции проверка старого гранта отклоняет действие.
- [x] **AC-P3.4 (Роли `getChatMember` и кэш):** Проверки (`RoleChecker`), `Router::authorize` (`check_access` / `RoleGrant`) и групповой middleware-гард (`RoleGuardLayer`); `Owner` включает `Admin` (обратное неверно). Кэш с ключом `(bot, chat, user)` и защитой от устаревших гонок при конкурентном `invalidate`/`Fresh`; `TTL = 0` отключает кэш; ошибки Telegram никогда не кэшируются как роли и не дают доступ; необратимые действия могут требовать свежую проверку.

<a id="p4"></a>

### P4. Метаданные команд и подписка `allowed_updates`

**Статус:** Реализовано (`M2`) · **Зависимости:** [`P2`](#p2), [`R2`](#r2) · **Код:** [`metadata.rs`](../crates/core/src/metadata.rs), [`commands.rs`](../crates/tokio/src/commands.rs), [`polling.rs`](../crates/tokio/src/polling.rs), [`webhook.rs`](../crates/tokio/src/webhook.rs), [`p3_p4_p7_runtime.rs`](../crates/tokio/tests/p3_p4_p7_runtime.rs)

Метаданные собираются на этапе сборки плагинов; обычный статический диспатч не обходит реестр описаний на каждом сообщении.

**Критерии приёмки (AC):**
- [x] **AC-P4.1 (Автопубликация меню команд):** Opt-in публикация (`Polling::sync_commands`, `WebhookHandle::setup_with_commands`, `publish_commands`); описанные команды из вложенных модулей нормализуются, валидируются (имя, описание `1..=256`, лимит 100 команд), сортируются и дедуплицируются с приоритетом первого описания. Отсутствующие команды не фабрикуются переводом; пустое меню не стирает существующее без явного запроса.
- [x] **AC-P4.2 (Локали, скоупы и ошибки старта):** Пример с двумя локалями и двумя скоупами проверяет все пары, исключения, фоллбэк-переводы и интеграцию с [`E3`](#e3). Ошибка `setMyCommands` или невалидный план всплывают при старте до `on_start` с корректным откатом акторов и `on_stop(Status::Failed)`.
- [x] **AC-P4.3 (Статический вывод `allowed_updates`):** При статически известном наборе объединяются требования дочерних ветвей, `callback_query` и явные дополнения; пустые ветки не влияют. Любой непрозрачный кастомный матчер (`on_message`), `fallback`, `filtered` или `unknown` отключает автосужение (при этом opt-in виды Telegram `chat_member`, `message_reaction`, `message_reaction_count` сохраняются), и дополнительные поля его не включают обратно. Проверены вычисленный список, JSON поллинга, явный override, перезапуск после узкой подписки и [`R4`](#r4) вебхуки.

<a id="p5"></a>

### P5. Ответы, форматирование и стриминг текста

**Статус:** Реализовано (`M2` + расширение `M5`) · **Зависимости:** [`C1`](#c1), [`P1`](#p1) · **Код:** [`format.rs`](../crates/core/src/format.rs), [`reply.rs`](../crates/client/src/reply.rs), [`stream.rs`](../crates/client/src/stream.rs), [`p5_p6_replies_and_keyboards.rs`](../tests/p5_p6_replies_and_keyboards.rs)

Высокоуровневый API ответов поверх `Execute<R>` с автоматическим таргетингом и `RichText` без ручных UTF-16 смещений.

**Критерии приёмки (AC):**
- [x] **AC-P5.1 (Операции ответа и виды контента):** Раздельные reply, quote (деградирует в обычный send без исходного сообщения при известной цели), forward, edit text и edit markup. Вызов без `.await` ничего не отправляет. Покрыты текст, клавиатуры, dice, опросы, стикеры, фото, сырые байты, file URL, альбомы, инвойсы (`Reply::invoice`) и платные медиа (`Reply::paid_media` из [`E2`](#e2)).
- [x] **AC-P5.2 (Форматирование и UTF-16 сущности):** На одном документе снапшотятся HTML, Markdown, MarkdownV2 и plain text + `MessageEntity` (bold, italic, underline, strike, spoiler, code, pre с языком, link, mention, custom emoji, переносы, цитаты, недоверенный ввод). Экранирование в коде и URL различается; `🌊` имеет UTF-16 длину `2`; пустые спаны не создают сущностей; `parse_mode` и `entities` никогда не шлются вместе.
- [x] **AC-P5.3 (Разбиение длинных сообщений):** Перенос по последнему `\n`, затем по пробелу, затем по валидной границе. Тесты на `4095`, `4096` и `4097` UTF-16 code units и с эмодзи на границе разбиения восстанавливают исходный текст без потерь. Для форматированных кусков пересчитываются диапазоны сущностей или возвращается явная ошибка до отправки.
- [x] **AC-P5.4 (Стриминг текста):** Создаёт сообщение или редактирует заданное, троттлит частоту правок, переносит переполнение в новое сообщение, не оставляет курсор и пустой хвостовой чанк. Пустой стрим делает 0 запросов. Временная ошибка позволяет продолжить; начальная и финальная ошибки выходят наружу; отмена останавливает таймер.
- [x] **AC-P5.5 (Совместимость с logged effects):** При имитации успешной отправки с потерей ответа сохранённый переход остаётся, а отправка получает статус `Unknown`. Восстановление снапшота никогда не прогоняет живой плагин повторно ради воссоздания ответа.

<a id="p6"></a>

### P6. Клавиатуры и типизированные колбэки

**Статус:** Реализовано (`M2`) · **Зависимости:** [`P1`](#p1), [`P3`](#p3), [`C1`](#c1) · **Код:** [`keyboard.rs`](../crates/core/src/keyboard.rs), [`scope.rs`](../crates/core/src/scope.rs), [`conversation.rs`](../crates/testing/src/conversation.rs), [`p5_p6_replies_and_keyboards.rs`](../tests/p5_p6_replies_and_keyboards.rs)

Добавляет конструкторы рядов/сеток, кодек payload кнопок и управление ответами на `callback_query`.

**Критерии приёмки (AC):**
- [x] **AC-P6.1 (Reply и Inline клавиатуры):** Reply-клавиатуры: кнопки, ряды, сетки, скрытие, one-time, persistent, resize, selective, placeholder, force reply, матчинг ответов; кнопки contact, location, poll, users, chat, WebApp. Inline-клавиатуры: callback, URL, WebApp, switch inline query (текущий/другой чат), copy text, неактивные кнопки. Ширина сетки `0` возвращает ошибку.
- [x] **AC-P6.2 (Кодек `callback_data` и лимит 64 байт):** Пространства имён, разделители, `String / int / bool` и пользовательские типы. Однозначный round-trip и тесты на `0`, `1`, `64` и `65` байт после кодирования с кириллицей. Чужой префикс проходит мимо; битый payload под своим префиксом не запускает действие; спецсимволы не ломают фильтрацию.
- [x] **AC-P6.3 (Единый флаг ответа и 3 нажатия на очистку):** `toast`, `alert`, тихий ответ и автоответ разделяют один per-update флаг (ручной подавляет автоответ). Устаревший `message_id`, чужой владелец, старая ревизия или истечение дают 1 ответ и 0 мутаций. Повтор клика после успешной очистки в `Idle` и во время нового `Upload` даёт ровно 1 очистку на все 3 попытки, 1 уведомление на каждый устаревший клик и не трогает новый `Upload`. В `M4` проверен возврат из [субдиалога (`D5`)](#d5). Редактирование кнопок не требует переотправки текста.
- [x] **AC-P6.4 (Эфемерные ответы и серверные права):** Эфемерные ответы для явных получателей и колбэков (включая фото). Права проверяются на сервере при каждом подтверждении: декодированный payload кнопки сам по себе полномочий не даёт.
- [x] **AC-P6.5 (Проверка админки через клики по меткам [`T1`](#click)):** Смена пользователя, отзыв права после показа кнопки и повтор старого клика после старта новой загрузки проверяют состояние обеих сессий, счётчик очисток и точный `answerCallbackQuery` на каждый клик.

<a id="p7"></a>

### P7. Альбомы (media groups) и действия в чате

**Статус:** Реализовано (`M2`) · **Зависимости:** [`C3`](#c3), [`P1`](#p1), [`R1`](#r1) · **Код:** [`crates/client/src/album.rs`](../crates/client/src/album.rs), [`crates/core/src/album.rs`](../crates/core/src/album.rs), [`crates/client/src/chat_action.rs`](../crates/client/src/chat_action.rs), [`crates/tokio/src/chat_action.rs`](../crates/tokio/src/chat_action.rs), [`p3_p4_p7_runtime.rs`](../crates/tokio/tests/p3_p4_p7_runtime.rs), [`p7_logged_albums.rs`](../crates/sqlite/tests/p7_logged_albums.rs)

**Критерии приёмки (AC):**
- [x] **AC-P7.1 (Исходящие альбомы):** 2-10 элементов; фото и видео можно смешивать; документы и аудио образуют однородные группы; прочие комбинации по закреплённой схеме `sendMediaGroup`. Неверный состав, `1` или `11` элементов отклоняются до чтения файлов; порядок и подписи сохраняются.
- [x] **AC-P7.2 (Входящая сборка альбомов):** Подключается opt-in (`Registry::media_groups`, по умолчанию выключено); части с общим `media_group_id` из разных чатов не смешиваются. Новая часть продлевает окно; истёкший таймер с устаревшим поколением не сбрасывает обновлённый альбом. Проверены поздние фрагменты, смена группы, лимиты буфера (`max_parts_per_group`, `max_buffered_groups`), `AlbumShutdown::{Flush, Drop}`, порядок телеметрии (`TurnFinished` до `ActorExited`), пауза idle-eviction и `RestartBudget`/карантин при панике. Во время одиночного ожидания [`D1`](#d1) фото приходят по одному.
- [x] **AC-P7.3 (Точка подтверждения и безопасность):** Заданы момент подтверждения частей и принадлежность аннотаций; поддержка в [logged mode (`S7`)](#s7) проверена на SQLite в [`p7_logged_albums.rs`](../crates/sqlite/tests/p7_logged_albums.rs) (краш между Tx1 и Tx2, дедупликация, реальный `Program` + `Router` и атомарный flush-коммит). Права для собранного действия перепроверяются; данные первого отправителя не перетекают в фрагменты другого.
- [x] **AC-P7.4 (Действия в чате `typing` / upload):** Срабатывают немедленно и повторяются с настраиваемым интервалом (профиль Telega: 4 с). Таймер останавливается и дожидается завершения при успехе, ошибке, отмене, таймауте и выходе владельца; таргетинг топика сохраняется.

---

<a id="track-client"></a>

## 16. Трек C. Клиент и покрытие Telegram Bot API (`C1`-`C7`)

Источник: [docs/roadmap/client.md](roadmap/client.md) · Код: [`relega-client`](../crates/client/README.md), [`codegen`](../codegen/README.md), [`relega-reqwest`](../crates/reqwest/README.md), [`relega-ureq`](../crates/ureq/README.md) · ADR: [bot-api](decisions/accepted/architecture/bot-api.md), [client](decisions/accepted/architecture/client.md), [http-transports](decisions/accepted/architecture/http-transports.md)

Telegram-клиент автономен: плагин может зависеть от одного типизированного запроса `Execute<SendMessage>`, а веб-чат остаётся полностью свободным от клиента, моделей Telegram и HTTP-транспортов.

<a id="c1"></a>

### C1. Полная кодогенерация API из контракта

**Статус:** Реализовано (`M1a`) · **Зависимости:** [`B0`](#b0) · **Код:** [`requests.rs`](../xtask/src/codegen/requests.rs), [`builders.rs`](../xtask/src/codegen/builders.rs), [`crates/client/src/lib.rs`](../crates/client/src/lib.rs)

Генератор читает `fields` и `returns` всех методов; добавление нового метода поверх известных типов не меняет код клиента. Поддержаны `Transport`, `LocalTransport` и `SyncTransport`.

**Критерии приёмки (AC):**
- [x] **AC-C1.1 (Вывод типов и точечное мокирование):** `GetMe` выводит `BotFullInfo`, `GetUpdates` выводит `Vec<Update>`, `CopyMessage` выводит `MessageId`. Мок одного `Execute<SendMessage>` не требует реализации остальных методов ([`client.rs`](../crates/client/tests/client.rs)).
- [x] **AC-C1.2 (Сериализация и билдеры вложенных структур):** Обязательные аргументы передаются в конструктор; невыставленные опциональные поля опускаются из JSON, а явные `false`, `0` и пустые списки сохраняются. Работают `InlineKeyboardButton::new("Yes").callback_data("yes")` и `InputMediaPhoto::new("cached").caption("Summer")`.
- [x] **AC-C1.3 (Адресация и ранняя валидация):** Обычные сообщения принимают числовой ID или `@channel`; 14 методов дают `for_callback` без `chat_id` или `receiver_user_id`. Отсутствие получателя или конфликт целей редактирования отклоняются до транспорта. Есть [porting guide](../crates/client/PORTING.md).
- [x] **AC-C1.4 (Диагностика `Update::event()`):** `{"update_id":1}` даёт `UpdateEventError::Empty`; `{"update_id":1,"future_event":{"x":7}}` даёт `UpdateEvent::Unknown` с данными из `Update.extra`; неоднозначное событие возвращает ошибку с именами полей ([`update_event.rs`](../crates/types/tests/update_event.rs)).
- [x] **AC-C1.5 (Контроль дрейфа генерации):** `cargo relega codegen --check` ловит расхождения с контрактом; неизвестный тип, дубликат параметра или несовпадение имени метода обрывают генерацию с указанием места; смена опциональности меняет тип поля.
- [x] **AC-C1.6 (Независимость от рантайма):** [`independent.rs`](../crates/client/tests/independent.rs) работает через `Rc` и sync-транспорт без исполнителя (JSON, multipart, ошибки Telegram, валидация до транспорта, отказ неподдерживаемых загрузок).

<a id="c2"></a>

### C2. HTTP-адаптеры: `reqwest` и `ureq`

**Статус:** Реализовано (`M1b`) · **Зависимости:** [`C4`](#c4) · **Код:** [`crates/http`](../crates/http/README.md), [`crates/reqwest`](../crates/reqwest/README.md), [`crates/ureq`](../crates/ureq/README.md)

`relega::telegram(token)?` (дефолтная фича `reqwest`) и `relega::telegram_sync(token)?` (`ureq`) работают поверх общих HTTP-правил. Тесты `cargo relega test http` гоняют локальные серверы без реального токена и различают потерю ответа на `sendMessage` (`Outcome::Unknown`), сбой поллинга (`Transient`) и неверный ввод (`Permanent`).

**Критерии приёмки (AC):**
- [x] **AC-C2.1 (Конверты и ошибки HTTP):** Локальный сервер проверяет JSON POST, методы без параметров, `200`, `400` с Telegram-конвертом, `429` с `retry_after`, `502` с HTML, битый JSON и разрыв соединения. Различаются ошибки транспорта, кодирования, декодирования, противоречивого конверта и Telegram API; не-2xx с валидным Telegram-конвертом доходит как ошибка Telegram, шлюз без конверта как транспортная ошибка статуса.
- [x] **AC-C2.2 (URL, токен и защита от утечек):** Base URL с префиксом пути работает со слэшем и без. Пустые и заведомо невалидные токены отклоняются до старта. Диагностики Relega не содержат токен даже при ошибке соединения; wire-трассировка сторонних библиотек отключена.
- [x] **AC-C2.3 (Таймауты и отмена long polling):** `getUpdates` укладывается в response timeout с запасом; слишком короткий таймаут диагностируется явно; отмена `Future` обрывает ожидание и освобождает ресурсы (для async-клиента). Локальный сервер и мок возвращают один и тот же тип результата.
- [x] **AC-C2.4 (Чистый граф клиента):** `cargo tree` для `relega-client` без адаптера не содержит ядра, HTTP-стека, БД и обязательного рантайма; есть автономный пример [`send_message.rs`](../crates/reqwest/examples/send_message.rs) без `Bot`.
- [x] **AC-C2.5 (Изолированная сборка с `ureq`):** Сборка только с фичей `ureq` не тянет Tokio, Hyper и reqwest; [`ureq/tests/http.rs`](../crates/ureq/tests/http.rs) покрывают конверты ошибок, JSON/multipart, лимиты размера, запрет редиректов и отсутствие ретраев после обрыва.

<a id="c3"></a>

### C3. Файлы, загрузки и скачивания

**Статус:** Реализовано (`M2`) · **Зависимости:** [`C1`](#c1), [`C2`](#c2) · **Код:** [`files.rs`](../crates/client/src/files.rs), [`album.rs`](../crates/client/src/album.rs), [`download.rs`](../crates/client/src/download.rs), [`files.rs` tests](../crates/client/tests/files.rs), [`reqwest/files_http.rs`](../crates/reqwest/tests/files_http.rs), [`ureq/files_http.rs`](../crates/ureq/tests/files_http.rs)

`InputFile::{id, url, bytes, path, reader, stream}`, валидированный `Album` для `SendMediaGroup`, валидация MIME/заголовков по RFC 9110, защита одноразовых потоков и потоковые скачивания (в память, на диск с RAII-очисткой temp-файла или чанками). В сборке без `std` (только `alloc`) доступны ID, URL и bytes.

**Критерии приёмки (AC):**
- [x] **AC-C3.1 (JSON против multipart и `attach://`):** ID и URL остаются строками JSON; хотя бы один локальный файл переключает запрос на multipart. Каждый `attach://` ссылается ровно на одну часть, одинаковые имена файлов не конфликтуют; вложенные обложки, миниатюры, стикеры и смешанные альбомы проверены парсингом реального HTTP-тела.
- [x] **AC-C3.2 (Целостность и безопасность заголовков):** Сырые байты сохраняются, каждый запрос получает свежий boundary, недопустимые символы в имени файла/MIME/поля не могут инъецировать заголовки, отсутствующий файл диагностируется до отправки, отмена закрывает источник.
- [x] **AC-C3.3 (Скачивание `getFile` и O(1) память):** Цепочка `getFile -> path -> download` в память, файл или поток. Проверены отсутствие пути, пустые файлы, лимиты размера, обрыв посреди потока, очистка неполного temp-файла, отсутствие токена в ошибках и верхняя граница буфера памяти независимо от размера файла.
- [x] **AC-C3.4 (Адресация `P1` и `NonReplayable`):** Фото в колбэках и альбомы в топиках сохраняют все валидные поля адресации [`P1`](#p1). Попытка повторить одноразовый поток возвращает `ClientError::NonReplayable`; повторяемое тело следует политике метода из [`C5`](#c5).

<a id="c4"></a>

### C4. Полнота покрытия всех 194 методов

**Статус:** Реализовано (уровень контракта, `M1a`) · **Зависимости:** [`C1`](#c1) · **Код:** [`contract.rs`](../crates/client/src/contract.rs), [`telega_api.rs`](../crates/client/tests/telega_api.rs)

Структурные проверки читают закреплённую схему `10.5` независимо от генератора и сравнивают реально сериализованный запрос.

**Критерии приёмки (AC):**
- [x] **AC-C4.1 (Сигнатуры 194 методов и 997 полей):** Точное равенство множеств всех 194 имён методов, 997 вхождений параметров, типов, опциональности, массивов и альтернатив; 9 методов без параметров не требуют фиктивных аргументов.
- [x] **AC-C4.2 (Пейлоады и 13 файловых методов):** У каждого метода есть проверка минимального запроса и успешного ответа; максимальные запросы строятся по совместимым группам полей; 13 методов с прямым `InputFile` и вложенными файлами проверены отдельно.
- [x] **AC-C4.3 (14 методов `ephemeral_message_parameters`):** Проверены оба режима (полный и callback-only); опциональный `chat_id` в `sendGift` существует по иной причине и исключён из этих 14.
- [x] **AC-C4.4 (7 дуальных ответов `Message | Boolean`):** Оба варианта проверены и типизированно доступны для `editMessageText`, `editMessageCaption`, `editMessageMedia`, `editMessageLiveLocation`, `editMessageReplyMarkup`, `stopMessageLiveLocation` и `setGameScore`.
- [x] **AC-C4.5 (Регрессии Telega 4.0.1):** `copyMessages` и `forwardMessages` возвращают массив ID; `getCustomEmojiStickers` и `getGameHighScores` возвращают массивы объектов; `sendMessageDraft` возвращает `bool` (успех не превращается в повторную отправку из-за ошибки декодера).
- [x] **AC-C4.6 (Мутационный тест обновлений):** Мутация одного типа, флага опциональности, метода, тега или вида события в тестовой копии спеки ломает проверку с указанием diff и места правки.

<a id="c5"></a>

### C5. Трансформеры, классификация ошибок и ретраи

**Статус:** Реализовано (`M2`) · **Зависимости:** [`C1`](#c1), [`C2`](#c2) · **Код:** [`error.rs`](../crates/client/src/error.rs), [`middleware.rs`](../crates/client/src/middleware.rs), [`retry.rs`](../crates/client/src/retry.rs), [`middleware_retry.rs`](../crates/client/tests/middleware_retry.rs)

Однократный `Client<T>` остаётся по умолчанию; `RetryPolicy::telega()` включается явно и делит расчёт попыток между async и sync клиентами.

**Критерии приёмки (AC):**
- [x] **AC-C5.1 (Конвейер `Transformer`):** Два трансформера работают в порядке `A -> B -> transport -> B -> A` (изменение тела, кэшированный ответ, отмена, проброс). `DefaultParseMode` не перезаписывает явный `parse_mode` и не добавляется при выставленных `entities`. `GetMeCache` изолирован на бота, явно инвалидируется и не кэширует ошибки.
- [x] **AC-C5.2 (Классификация ошибок Telegram):** Доступны `retry_after`, `migrate_to_chat_id`, `Outcome::{Transient, Permanent, Unknown}` и предикаты для blocked user, deactivated account, missing chat, kicked bot, uneditable message, unmodified message и message too long. Подстрока с неподходящим кодом остаётся общей ошибкой; исходное описание сохранено.
- [x] **AC-C5.3 (Профиль Telega и политики `RetryOn`):** До 4 попыток всего, начальная задержка 1 с, потолок 30 с, jitter в верхней половине интервала. Политики для `5xx` и обрывов транспорта настраиваются независимо (`Never / OnlyIdempotent / Always`); `OnlyIdempotent` исключает неизвестные методы; у `429` отдельные проверки задержки и бюджета.
- [x] **AC-C5.4 (Граничные кейсы под виртуальными часами):** С `RetryPolicy::telega()` обрыв после `sendMessage` даёт 1 попытку и `Outcome::Unknown`; `getMe` на серии `5xx` делает 4 попытки; обычный `Client<T>` отправляет оба метода 1 раз. `429` с `retry_after = 60` повторяется, с `61` возвращается сразу. Бюджет 1 попытки, отмена во время паузы и `NonReplayable` тело подавляют ретраи.
- [x] **AC-C5.5 (Аудит таблицы идемпотентности):** [`method_info.rs`](../crates/types/src/generated/method_info.rs) аудируется по именам методов на каждом обновлении API; отдельные тесты закрепляют `sendChatAction`, `answerGuestQuery` и `answerWebAppQuery`; прямые и очередные вызовы используют один расчёт попыток.

<a id="c6"></a>

### C6. Очередь исходящих запросов и рассылка (`Broadcast`)

**Статус:** Реализовано (`M3`) · **Зависимости:** [`C5`](#c5) · **Код:** [`queue.rs`](../crates/tokio/src/queue.rs), [`broadcast.rs`](../crates/tokio/src/broadcast.rs), [`queue_broadcast.rs`](../crates/tokio/tests/queue_broadcast.rs)

`RequestQueue` подключается к `Client<T>` как `Transformer`. Состояние очереди и рассылок локально в процессе.

**Критерии приёмки (AC):**
- [x] **AC-C6.1 (Лимиты Telegram под виртуальными часами):** 30 допусков/с глобально, до 100 in-flight, 1/с для личного чата, 20/мин для группы, выселение простаивающих лимитеров через 1 минуту. Числовой target извлекается до сериализации (включая multipart); `@username` явно подпадают под глобальный лимит.
- [x] **AC-C6.2 (Приоритеты, bypass и panic-safety):** `getUpdates` обходит очередь; медленный запрос держит свой пермит без блокировки остальных слотов; ретраи клиента идут внутри того же пермита. Два уровня приоритета резервируют ёмкость для интерактивных ответов во время рассылки. Политика выбирается на типизированном запросе (`Request::with_rule`). Проверены лимит ожидания, отказ при переполнении, освобождение слота при панике и пробуждение ожидающих при shutdown.
- [x] **AC-C6.3 (Рассылка `Broadcast` 25/с):** Принимает список или ленивый источник; запускается до конца или через `progress()`, `cancel()`, `wait().await`. Проверены неизвестное общее число получателей, монотонный прогресс, инвариант `done = sent + blocked + failed` и остановка вычитывания источника при отмене.
- [x] **AC-C6.4 (Обработка финального `429` и сравнение `Burst` vs `Smooth`):** При финальном `429` (в тесте `retry_after = 120` с выше потолка клиента) раннер повторяет получателя 1 раз после одного окна рассылки (2 вызова при повторном `429`, 1 инкремент `retried_429`). Измерена интерактивная задержка без рассылки, с `Pacing::Burst` и `Pacing::Smooth`.

<a id="c7"></a>

### C7. Поддержка актуальности Bot API

**Статус:** Реализовано (`M1b`) · **Зависимости:** [`C4`](#c4), [`C2`](#c2) · **Код:** [`source.json`](../codegen/source.json), [`api_check.rs`](../xtask/src/api_check.rs), [`api_diff.rs`](../xtask/src/api_diff.rs), [`api-watch.yml`](../.github/workflows/api-watch.yml)

Закреплена схема Bot API `10.5` с проверкой SHA-256. Обычные сборки работают офлайн; `cargo relega api-watch` идёт по расписанию и различает задержку провайдера от ошибки скачивания. Целевой SLA на следующие версии: проверенный клиент с примером миграции в течение 1 недели после анонса Telegram или названный блокер.

**Критерии приёмки (AC):**
- [x] **AC-C7.1 (Структурный `api-diff`):** Сравнение двух локальных снапшотов (`10.4` vs `10.5`) выводит добавленные, удалённые и изменённые методы, возвращаемые типы, поля, опциональность и виды событий; детектирует смену типа поля без изменения числа методов; каждая версия несёт свои ожидаемые счётчики для [`C4`](#c4).
- [x] **AC-C7.2 (Миграция `10.4 -> 10.5`):** Проверены переход `getMe` с `User` на `BotFullInfo` (клиент, старт, `on_start(&BotFullInfo)`), `setMySettings`, `WriteAccessAllowed.inviter` и замена `text` на `blocks` в обоих типах расширяемых цитат (старые данные `10.4` либо декодируются, либо дают понятную ошибку миграции).
- [x] **AC-C7.3 (Полный прогон после обновления):** Закреплена ревизия источника, перепрогнаны [`C1`](#c1), [`C4`](#c4) и [`C2`](#c2) на новой схеме, проверены политики ретраев новых методов, скомпилирован пример потребителя до/после миграции, обновлены [`PORTING.md`](../crates/client/PORTING.md) и [раздел дельты паритета](#track-parity).

---

<a id="track-ecosystem"></a>

## 17. Трек E. Фичи экосистемы Telegram (`E1`-`E5`)

Источник: [docs/roadmap/ecosystem.md](roadmap/ecosystem.md)

Все методы Bot API доступны напрямую через [`C4`](#c4). Отдельный модуль добавляется только когда убирает шаблонный код или закрывает конкретный класс ошибок. Локализация, проверка Mini Apps и транспорт подключаются независимо друг от друга.

<a id="e1"></a>

### E1. Deep Links и Inline-режим

**Статус:** Реализовано (`M5`) · **Зависимости:** [`P1`](#p1), [`P4`](#p4), [`C1`](#c1) · **Код:** [`deep_link.rs`](../crates/core/src/deep_link.rs), [`deep_link_api.rs`](../src/deep_link_api.rs), [`inline.rs`](../crates/client/src/inline.rs), [`store_e1_e2.rs`](../examples/store/tests/store_e1_e2.rs)

**Критерии приёмки (AC):**
- [x] **AC-E1.1 (Deep Links):** Поддержка `start`, `startgroup` и `startapp` с явным username бота или полученным из `getMe` / `GetMeCache` (с локальной валидацией payload до сетевого `getMe`). Проверены допустимый алфавит, длины `0`, `1`, `64` и `65`; для кодируемых payload проверены `48` и `49` сырых байт, Unicode, битый ввод и извлечение из команды с `@bot` (`deep_link_start*`). Валидный ID из ссылки сам по себе прав не даёт.
- [x] **AC-E1.2 (Билдеры inline-результатов):** Упорядоченные билдеры `InlineResults` для article с описанием, photo с подписью, video, document, location и произвольных типизированных результатов; отдельно проверены `is_personal`, `cache_time`, кнопка и `chosen_inline_result`. В запросе нет выдуманного `chat_id`.
- [x] **AC-E1.3 (Пагинация `InlinePage`):** Для 21 элемента по 10 отдаёт страницы `10`, `10` и `1` без `next_offset` на последней; для ровно 20 элементов лишний запрос не выполняется. Обрабатываются пустая строка, мусор, отрицательные числа, выход за границы, `usize::MAX` без переполнения и неверный размер страницы; ответ никогда не превышает лимит Telegram.

<a id="e2"></a>

### E2. Платежи, Stars и платные медиа

**Статус:** Реализовано (`M5`) · **Зависимости:** [`P1`](#p1), [`P3`](#p3), [`D1`](#d1), [`S3`](#s3) · **Код:** [`payments.rs`](../crates/client/src/payments.rs), [`examples/store`](../examples/store/README.md), [`store_e1_e2.rs`](../examples/store/tests/store_e1_e2.rs) · **Пример:** [10 Store](#parity-examples)

По контракту Telegram Stars одобрение `pre_checkout_query` ещё не разрешает выдачу товара.

**Критерии приёмки (AC):**
- [x] **AC-E2.1 (Счета `Invoice`):** XTR принимает одну цену (`> 0`) без `provider_token`; стандартные счета поддерживают список цен в минимальных единицах, фото, чаевые, контактные поля, provider data, доставку, `start_parameter`, клавиатуру и редактирование `provider_token` в `Debug`; отправка счёта и создание ссылки возвращают разные типы; `Reply::invoice` и `Reply::paid_media` поддержаны.
- [x] **AC-E2.2 (Доставка `Shipping`):** Ответ с тарифами или отказом с причиной; невалидная комбинация `ok` (включая `ok: true` с пустыми `shipping_options`) и текста ошибки отклоняется до отправки.
- [x] **AC-E2.3 (`pre_checkout_query` в окно 10 с):** Проверка заказа, покупателя, суммы, валюты и наличия; положительный и отрицательный ответы взаимоисключаемы. Под виртуальными часами запрос попадает в реальный `store_plugin` во время ожидания оплаты (`wait_successful_payment`) и укладывается в 10 секунд даже при реальном насыщении bulk-уровня очереди [`C6`](#c6).
- [x] **AC-E2.4 (`successful_payment` и идемпотентная выдача):** Чужой заказ, несовпадающий payload или сумма не закрывают ожидание. Две доставки одного `charge_id` (в том числе под двумя `update_id`) дают ровно одну выдачу. В durable turn выдача и намерение уведомления фиксируются вместе; проверен рестарт до отправки уведомления; потеря ответа уведомления переводит в `Unknown` только эффект, оставляя заказ оплаченным после рестарта и replay.
- [x] **AC-E2.5 (Пост-платёжные операции и платные медиа):** Баланс, история, durable-возврат Stars (фиксация `Pending` до `refundStarPayment`, `Unknown` при обрыве, повторный возврат видит текущий статус операции), подписки; отдельно `sendPaidMedia` (валидация `star_count >= 1`, `1..=10` элементов) и событие `purchased_paid_media` с привязкой payload.

<a id="e3"></a>

### E3. Локализация (`i18n`)

**Статус:** Реализовано (`M4`) · **Зависимости:** [`P3`](#p3) (`P4` для меню команд) · **Код:** [`crates/i18n`](../crates/i18n/README.md), [`e3_i18n.rs`](../crates/i18n/tests/e3_i18n.rs), [`examples/restaurant/locales/`](../examples/restaurant/locales/en.toml)

Аналог `telega_i18n`: без Telegram-зависимостей по умолчанию (опциональная фича `telegram` добавляет `user_language_code` и `build_set_my_commands`); путь до перевода тестируем без Telegram.

**Критерии приёмки (AC):**
- [x] **AC-E3.1 (Загрузчики каталогов):** Один словарь загружается из памяти, JSON, TOML и директории файлов; проверены вложенные ключи, интерполяция, пустые переводы, битые файлы и коллизии имён; ошибки загрузки называют путь файла и ключ.
- [x] **AC-E3.2 (Разрешение локали и фоллбэки):** Явный выбор пользователя перебивает `language_code` и дефолт. Цепочка поиска: точная локаль -> базовый язык (`en-US -> en`) -> настроенные фоллбэки -> дефолтная локаль -> сам ключ. Проверены отсутствующие ключи, защита от циклов фоллбэка и отсутствие утечек между обновлениями.
- [x] **AC-E3.3 (Плюрализация):** Для `ru`, `uk`, `be` проверены `1`, `2`, `5`, `11`, `21`, `22`, `25`; для прочих языков базовое английское правило и форма `other` (полный CLDR вне скоупа паритета).
- [x] **AC-E3.4 (Живое переключение языка в ресторане):** Смена языка на открытом экране обновляет описания команд, тексты, ошибки, кнопки, метки виджетов и ответы устаревших кнопок; стабильные ID действий в БД, текущий выбор и введённая дата сохраняются.
- [x] **AC-E3.5 (Кросс-канальный каталог):** Общий каталог рендерит один промпт в Telegram- и Web-плагине; смена языка в одной сессии не влияет на другую; форматирование Telegram и экранирование браузера остаются в своих адаптерах.

<a id="e4"></a>

### E4. Mini Apps и проверка доверенных данных

**Статус:** Реализовано (`M5`) · **Зависимости:** [`C1`](#c1), [`P1`](#p1) · **Код:** [`crates/webapp`](../crates/webapp/README.md), [`e4_webapp.rs`](../crates/webapp/tests/e4_webapp.rs), [`compile_fail.rs`](../tests/compile_fail.rs)

Типобезопасное разделение парсинга (`InitData::parse`) и криптографической верификации (`verifier.verify(...)`) по официальному формату Telegram и формату сторонней проверки (аналог `telega_webapp`).

**Критерии приёмки (AC):**
- [x] **AC-E4.1 (Типовая граница доверия):** User, chat, `auth_date`, `query_id` и опциональные поля декодируются в типизированные структуры; передача неверифицированного `InitData` в защищённый обработчик ломает compile-fail тест.
- [x] **AC-E4.2 (Оба режима проверки подписи):** Официальный режим `bot-secret` и сторонний (`third-party`) для заданного `bot_id` и окружения: позитивные векторы и отказы на неверный секрет, подмену поля, отсутствие подписи, слишком длинную или неканонически дополненную подпись, чужого бота и смешивание test/prod окружений.
- [x] **AC-E4.3 (Время, секреты и `web_app_data`):** Под замороженными часами проверены точная граница возраста, просроченный payload и недопустимое время в будущем; секреты и сырой `initData` не попадают в ошибки и трассы; `answer_web_app_query` принимает только `VerifiedInitData` и возвращает `SentWebAppMessage`; отдельно парсится и матчится `web_app_data` в обычных сообщениях.

<a id="e5"></a>

### E5. Реакции, спецсобытия и Bot API 10.4

**Статус:** Реализовано (`M5`) · **Зависимости:** [`P1`](#p1), [`P4`](#p4), [`C4`](#c4) · **Код:** [`crates/core/src/reactions.rs`](../crates/core/src/reactions.rs), [`crates/client/src/reactions.rs`](../crates/client/src/reactions.rs), [`e5_reactions_and_104.rs`](../tests/e5_reactions_and_104.rs)

HTML-виджеты Telegram идут по проводу и имеют отдельный цикл жизни от виджетов окон диалогов [`D5`](#d5).

**Критерии приёмки (AC):**
- [x] **AC-E5.1 (Типизированные реакции):** Emoji, custom emoji, paid и будущие `Other` reactions разведены по типам; установка, множественные значения, `is_big`, очистка; добавленные/удалённые множества, дельты счётчиков, итоги, сортировка популярных, действие от имени чата, фильтры по конкретным эмодзи; запрет отправки неподдерживаемого типа реакции только потому, что он валиден на входе.
- [x] **AC-E5.2 (Типизированные спецсобытия):** Обработка polls, chat membership, join requests, boosts, business events, guest messages, managed bots, subscriptions и stopped message generation с проверкой выбора хендлера и целей ответа; пустые события не маскируются под текст.
- [x] **AC-E5.3 (Порт сьюты Bot API 10.4):** Проверены `sendWidget`, `sendSharedWidget`, `answerWidgetQuery`, `editMessageWidgetData` (включая `for_target`), `editSharedWidgetData`, `getChatShareThemeBackdrops`, `getUniqueGift` и `deleteBusinessAccountGift`; для обоих видов `widget_query` проверены наличие/отсутствие чата, автоподписка, разбор `data`/`sign_data`/`sent_transaction` и диагностируемая ошибка на неизвестный тег.
- [x] **AC-E5.4 (Точность полей и документация доступа):** Сохранены untagged inline-варианты (cached vs uncached), rich quotes (`RichBlock` + `TextQuote`), адреса TON (`RichText::TonAddress`), поля кошелька (`TonWalletCard`, `TonNft.index`, `TonWalletTransfer`) и тем чата (`ChatFullInfo.share_theme`), разметка описания верификации (`VerifyUser`/`VerifyChat`); длинные строковые суммы и индексы NFT не теряют точность; в документации офлайн-проверки схем отделены от реального доступа бота к фиче.

---

<a id="track-testing"></a>

## 18. Трек T. Тестовый DSL, стенды и критерии релиза (`T1`-`T4`)

Источник: [docs/roadmap/testing.md](roadmap/testing.md) · Код: [`relega-testing`](../crates/testing/README.md) · ADR: [conversation.md](decisions/accepted/testing/conversation.md)

Принцип пирамиды тестирования Relega: каждую гарантию проверять на самом дешёвом уровне, способном поймать её поломку (выбор шага в чистом переходе, адресация ответа в исходящем JSON, переживание рестарта во втором процессе поверх того же файла).

<a id="t1"></a>

### T1. Conversation DSL, изолированные хендлеры и вывод типов

**Статус:** Реализовано (`M1b`) · **Зависимости:** [`B0`](#b0) (`R2` для сетевых проверок) · **Код:** [`relega-testing`](../crates/testing/README.md), [`compile_fail.rs`](../tests/compile_fail.rs), [`dispatch_cost.rs`](../tests/dispatch_cost.rs), [`tests/standalone/echo`](../tests/standalone/echo/)

Покрывает 9 уровней пирамиды: локальная сущность (`DM2`), реплицированная сущность (`DM3`), чистая сцена (`Profile::step`), ключевые прикладные события (`events.rs`), одиночный Telegram-плагин, полная программа с `Client<Mock>`, WebSocket loopback, локальный HTTP-поллинг и внешний автономный потребитель.

**Критерии приёмки (AC):**
- [x] **AC-T1.1 (Изолированный запуск и фабрики):** `run_plugin` / `call_plugin`, проверка `Change` с зависимостями и без; детерминированные `Factory` для user, bot (`BotFullInfo` 10.5), chat, command, media, callback, inline и raw updates с переопределением любых полей и предсказуемыми ID/таймстемпами.
- [x] **AC-T1.2 (Стабы и точные диагностики):** Сохранены проверки порядка, получателя, текста, клавиатуры, отсутствия ответа и состояния; добавлен `mock::stub()` по методу и телу, `Gate`-задержки и обрывы соединения. Запрещено матчить кнопку подстрокой в `callback_data` или ответ прошлого шага; ошибки показывают файл, строку, ожидание и фактические вызовы.
- [x] **AC-T1.3 (Асинхронные прогоны):** `try_run_with(...).await` дожидается завершения; синхронный помощник при `Pending` направляет к async-форме; синхронизация ждёт явного завершения, а не таймаутов.
- [x] **AC-T1.4 (Вывод типов и compile-fail):** Внешний проект компилирует `Bot::new(deps).plugin((registration(), help))` без ручной записи типов цепочки; compile-fail тесты проверяют спан и подсказку (без привязки к точному тексту rustc) для отсутствующего сервиса, `Grant` без `.authorize`, фото вместо текста, неизвестного шага, неверных данных варианта и несовпадения типа ошибки.
- [x] **AC-T1.5 (Бенчмарк статического диспатча):** [`dispatch_cost.rs`](../tests/dispatch_cost.rs) сравнивает 8 и 32 хендлера по отдельности и группами на первом, последнем и промахнувшемся маршруте с замером размера `Future`, времени чистой/инкрементальной сборки и размера бинарника (любое стирание типов требует воспроизводимого обоснования).
- [x] **AC-T1.6 (Типизированные утверждения `expect_request`):** Точная проверка `Request::METHOD` и JSON-объекта (падает на `sendMessageDraft`, неверном `chat_id`, совпадении текста только в `callback_data` или вызове с прошлого шага), при сохранении мягкого `expect_api_call` для диагностики.
- [x] **AC-T1.7 (Внешний потребитель `Echo 00` в CI):** Вне воркспейса одна `app(api)` проходит `conversation()` и поллинг с `SIGINT` против локального HTTP-сервера на закреплённом Rust и MSRV `1.100.0`; задокументированы границы `Send` и зафиксированы число прямых зависимостей, объём бойлерплейта и время до первого ответа.

<a id="click"></a>

#### Подзадача `T1` для `M2`: Клики по подписям кнопок (`click("Yes")`)

- [x] **AC-T1.8 (Label-based clicks):** Реализовано в [`conversation.rs`](../crates/testing/src/conversation.rs) и [`tests/conversation.rs`](../crates/testing/tests/conversation.rs): шаг `click("Yes")` в `conversation()`, вытягивающий `message_id` из ответа мока и `callback_data` из отрисованной клавиатуры, с переключением автора через `as_user`. При 0 или >=2 совпадений показывает доступные подписи. Хендл кнопки сохраняет исходный `chat_id` и позволяет кликнуть по старой версии после редактирования с новым `query_id`; `send_callback` сохранён для поддельных payload.

<a id="t2"></a>

### T2. Рантайм-стенд, виртуальные часы и fault-тесты

**Статус:** Реализовано на хосте и в кластере (`M3`; конкурентный `rig`, `Gate`, `PollHarness`, кросс-бэкендный `verify_kv_backend`, CI `backends`, OS-краш-матрицы `S7`/`R4`/`S4`/`MSG5`/`S8`/`A4`/`M3`/`M4`, пример `08-group-bot`, реальный HTTP streaming в `r4_webhook.rs`, ботовой прогон `C6` `Burst` vs `Smooth` в `queue_broadcast.rs` и замеры 20 000 + 100 000 ключей в `cargo relega bench`; аппаратные замеры плат отслеживаются в `H1`/`H4`/`H5`) · **Зависимости:** [`R1`](#r1), [`S1`](#s1) · **Код:** [`rig.rs`](../crates/testing/src/rig.rs), [`gate.rs`](../crates/testing/src/gate.rs), [`rig` tests](../crates/testing/tests/rig.rs), [`queue_broadcast.rs`](../crates/tokio/tests/queue_broadcast.rs), [`post_r6_bench.rs`](../crates/cluster-net/tests/post_r6_bench.rs)

`Message.date` (`at(...)`) и часы таймеров рантайма управляются независимо.

#### Обязательные сценарии применения стенда `T2`

| Трек / этап | Статус | Первая обязательная проверка на стенде |
| --- | --- | --- |
| [`MSG1`](#msg1) операции | Готово | Таймаут `Ask` во время работы команды, получение исхода по ID; `Query` не меняет состояние; отброшенный `Signal` не создаёт долговечной работы. |
| [`MSG2`](#msg2) квитанции | Готово | Краш после приёма и после коммита, повтор той же команды и смена payload; раздельный подсчёт решений, коммитов и исходящих записей. |
| [`MSG3`](#msg3) + [`A4`](#a4) | Готово | Потеря ack курсора, реконнект во время live-публикации, принудительный retention gap; порядок, дедупликация и перепроверка прав. |
| [`MSG4`](#msg4) + [`H5`](#h5) | Хост готов, плата открыта | Остановка после `PUBACK` брокера, рестарт устройства, восстановление команды; потеря прикладного ack и подсчёт изменений у получателя. |
| [`MSG5`](#msg5) + [`D2`](#d2) | Готово | Двойная доставка таймера истёкшего ожидания после старта нового ожидания: завершить форму может только текущая попытка. |
| [`DM4`](#dm4) доставка | Готово | Остановка воркера после приёма операции получателем, но до записи ack в журнал; инспекция получателя и восстановленного outbox. |
| [`H1`](#h1), [`H4`](#h4) плата | Открыто | Реальные замеры загрузки, реконнекта и обрыва питания фиксируются отдельно от хост-тестов и кросс-сборки. |
| [`A3`](#a3) комнаты | Готово | Пауза одного читателя сокета при продолжении записи другим: границы очереди, очистка при разрыве, доставка здоровым читателям. |
| `M1b` (`R1`/`R2`) | Готово | Пауза одного хода на `Gate` и ожидание второго с тем же селектором ключей в тестах и поллинге. |
| `M2` (`D1`/`P7`) | Готово | Управление таймерами (`advance`, отдельно от `at`): прокрутка часов за дедлайн старого wait/альбома не сбрасывает новые wait и продлённые альбомы. |
| Ранний `M3` (`S7`) | Готово | На регистрации раздельно проверяются состояние сессии, число строк БД, число HTTP-запросов и известный исход отправки; убийство процесса на каждой границе. |

**Критерии приёмки (AC):**
- [x] **AC-T2.1 (Граница подтверждений и барьеры):** Покрыты все строки [границы подтверждений](#ack): `Gate`/`rig` в [`rig.rs`](../crates/testing/tests/rig.rs) плюс долговечные границы в [`durable_s7_msg2_msg3.rs`](../crates/sqlite/tests/durable_s7_msg2_msg3.rs), [`r4_webhook_durable.rs`](../crates/sqlite/tests/r4_webhook_durable.rs) и [`s6_disk_and_quorum.rs`](../crates/cluster-net/tests/s6_disk_and_quorum.rs); после shutdown нет зависаний и утекших пермитов; преднамеренно общая очередь ловит блокировку второго чата.
- [x] **AC-T2.2 (Мульти-бэкенд `S1` и рестарт процессов):** `verify_kv_backend` проходит на Memory, SQLite, PostgreSQL 17, Redis 7.4 и Valkey 8, реальные OS-краши проверены на SQLite и PostgreSQL, а восстановление `D2` и `cargo relega test backends` подключены в CI ([`S5.3`](#s5)).
- [x] **AC-T2.3 (Вебхуки, поллинг и запрет `sleep`):** Реальный HTTP streaming, chunked `413`, `bytes_read == 0` на `401` и гонки ответов проверены в [`r4_webhook.rs`](../crates/axum/tests/r4_webhook.rs) и [`r4_webhook_durable.rs`](../crates/sqlite/tests/r4_webhook_durable.rs); shutdown поллинга посреди батча и стабы с `429`/таймаутами проверены без фиксированных `sleep` ([`poll_http.rs`](../crates/tokio/tests/poll_http.rs), [`queue_broadcast.rs`](../crates/tokio/tests/queue_broadcast.rs)).
- [x] **AC-T2.4 (Профиль нагрузки как в Telega):** Ботовой прогон `C6` `Burst` vs `Smooth` с ленивой отменой и освобождением данных отчёта проверен в [`queue_broadcast.rs`](../crates/tokio/tests/queue_broadcast.rs), групповой бот `08` в [`examples/group`](../examples/group/README.md), а профили 20 000 и 100 000 ключей со сбросом до 0 живых владельцев подтверждены в `cargo relega bench` ([`post_r6_bench.rs`](../crates/cluster-net/tests/post_r6_bench.rs)).

<a id="t3"></a>

### T3. Драйвер диалогов, снапшоты и графы

**Статус:** Реализовано (`M4`) · **Зависимости:** [`D2`](#d2) и [`D4`](#d4) · **Код:** [`dialog_driver.rs`](../crates/testing/src/dialog_driver.rs), [`render.rs`](../crates/testing/src/render.rs), [`graph.rs`](../crates/testing/src/graph.rs), [`t3_snapshots.rs`](../crates/testing/tests/t3_snapshots.rs), [карта 56 снапшотов](roadmap/t3-snapshot-parity.md)

Расширяет [клики по меткам (`M2`)](#click) метаданными окон, ревизий и инстансов поверх реальной `Program`.

**Критерии приёмки (AC):**
- [x] **AC-T3.1 (`DialogDriver`):** Старт, чтение состояния и ID инстанса, смена чата и отправителя, отправка текста и фото, нажатие по action ID и `press_on_message` со старого сообщения (хранит исходный payload), явный выбор при дублях видимых меток; тестовый клиент поддерживает создание, правку, замену и удаление текстовых и медиа-сообщений.
- [x] **AC-T3.2 (Эквивалентность полному `Program`):** Результаты драйвера (данные, история, последовательность исходящих вызовов) совпадают с прогоном тех же обновлений через полную `Program`; рестарт посреди дочерней формы сохраняет стек; драйвер не обходит проверки прав и ревизий.
- [x] **AC-T3.3 (Снапшоты и 56 core snapshots Telega):** Канонический JSON, логи методов без токенов, сетки кнопок с payload, все режимы форматирования, UTF-16 спаны и кадры окон. Все 56 базовых снапшотов Telega размечены в [`t3-snapshot-parity.md`](roadmap/t3-snapshot-parity.md) как `ported / equivalent test / intentional difference`; изменение `callback_data` или получателя ломает снапшот.
- [x] **AC-T3.4 (Графы Flow и Dialog в DOT и Mermaid):** Граф `Flow` строится из деклараций без запуска эффектов; граф `Dialog` строится зондированием входов на фиксированном состоянии и изолированных сервисах с отметкой недостигнутых веток и лимитов обхода. Покрыты циклы, `Back`, дочерние окна, виджеты и детерминированный порядок узлов.

<a id="t4"></a>

### T4. Критерии релиза и сопровождение

**Статус:** Реализовано (`M5`, соблюдается на каждом майлстоуне) · **Проверки:** [dx.md](dx.md), [operations.md](operations.md), [ci.yml](../.github/workflows/ci.yml)

**Критерии приёмки (AC):**
- [x] **AC-T4.1 (Поведение и контрпримеры):** Все 11 из 11 ботов паритета (`00`-`10`, включая [`examples/group`](../examples/group/README.md)) проходят офлайн без живого токена; у каждого риска потери данных, нарушения прав или неверной цели есть контрпример.
- [x] **AC-T4.2 (Обратная совместимость контрактов):** Изменения спеки (`10.4 -> 10.5`, `api-diff`, `PORTING.md`), миграции схем `S2`/`D2`/`S8`, [migration-from-telega.md](migration-from-telega.md) и процедура безопасного дренажа активных диалогов при смене формата в [operations.md](operations.md) покрыты тестами и документацией.
- [x] **AC-T4.3 (Изоляция фич):** Подтверждено и проверяется в CI (`cargo relega graph`, `cargo relega lint` с `--no-default-features` и проверкой всех фич, `tests/standalone/mixed-consumer` для веб+Telegram, кросс-сборки ESP32-C3/C6/Xtensa для `relega-room`, `relega-cluster`, `relega-core --features cbor` и `relega-device`).
- [x] **AC-T4.4 (Чистая сборка и аудит зависимостей):** Все 5 внешних standalone-потребителей (`echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`) проходят вне воркспейса через `cargo relega test consumer` на закреплённом Rust и MSRV `1.100.0`; `cargo relega style` проверяет наличие `description`, `license` и `README.md` во всех крейтах `crates/*`; `cargo machete` и `cargo deny` работают в CI.
- [x] **AC-T4.5 (Эксплуатационные руководства):** Оформлены в [docs/operations.md](operations.md): поллинг и вебхуки от env до первого события, TLS, `/healthz` readiness, graceful shutdown, безопасный дренаж диалогов при апгрейде, восстановление БД, ручной replay, `systemd` и `Dockerfile` с ограничениями многопроцессного запуска.
- [x] **AC-T4.6 (Технический выход `M5`):** Проходят `cargo relega check`, `cargo relega test backends` (подключено в CI), `cargo relega test consumer` (5 внешних потребителей) и все 11 сценариев [матрицы паритета](#track-parity); список поддержанных версий и документированных отличий от `f29d114` зафиксирован в [parity.md](roadmap/parity.md).

---

<a id="track-releases"></a>

## 19. Релизы Telegram (`M0`-`M5`) и проверка персистентности

Источник: [docs/roadmap/releases.md](roadmap/releases.md), [docs/roadmap.md](roadmap.md#telegram)

Вехи `M1b`-`M5` измеряют Telegram-адаптер по [11 ботам паритета](#parity-examples). Номера версий и даты не закреплены; фреймворковые треки могут двигаться независимо.

<a id="m0"></a>

### M0. Prototype
**Статус:** Реализовано · **Состав:** локальная маршрутизация, сцены, прототип админки ([`B0`](#b0))

- [x] **Критерий выхода `M0`:** два независимых пользователя, отказ в доступе и неизменное состояние при отказе.

<a id="m1a"></a>

### M1a. Generated API
**Статус:** Реализовано · **Состав:** [`C1`](#c1), [`C4`](#c4)

- [x] **Критерий выхода `M1a`:** воспроизведение Bot API 10.5 (194 метода, 997 параметров, все 29 видов обновлений).

<a id="m1b"></a>

### M1b. Echo 00 в тестах и внешнем процессе
**Статус:** Реализовано (на Bot API 10.5) · **Состав:** [`C2`](#c2), [`C7`](#c7), [`P1`](#p1), [`R1`](#r1), [`R2`](#r2), [`T1`](#t1), ранние проверки `C5` и `T2`

**6 шагов закрытия `M1b` (все пройдены в CI на закреплённом Rust и MSRV `1.100.0`):**
- [x] **1. База [`T1`](#t1):** автономный Cargo-проект (`relega` с `tokio`, `relega-testing` в dev), passthrough-плагин перед echo, `/start`, `/help` и два текста через одну `app(api)`, ловля подмены получателя/метода и compile-fail диагностики на строке регистрации.
- [x] **2. Апгрейд схемы [`C7`](#c7):** diff `10.4 -> 10.5`, переход `getMe` на `BotFullInfo` в клиенте/моках/поллинге/`on_start`, обновление `PORTING.md`, детекция смены типа поля без смены числа методов.
- [x] **3. Разделение ключа и цели ответа [`P1`](#p1):** все 29 вариантов, команды, топики, business connections, чатлесс-колбэки (`inline_message_id` разрешает ответ и правку, запрещает `sendMessage` автору до HTTP).
- [x] **4. Классификация исходов [`C2`](#c2)/[`C5`](#c5):** async `reqwest`, sync `ureq`, Tokio-free транспорт; обрыв после `sendMessage` даёт 1 попытку и `Outcome::Unknown`, сбой поллинга даёт повтор с прежним `offset`, неверный ввод постоянен.
- [x] **5. Владельцы сессий [`R1`](#r1)/[`R2`](#r2)/[`T2`](#t2):** барьерный тест группового допуска в авторском API (`rig`), раздельные против общего ключа, задержка выхода старого владельца, 0 слотов и задач после выселения.
- [x] **6. Внешний запуск [Echo 00](#parity-examples):** на MSRV и закреплённом Rust против локального Bot API, проверка порядка ответов, `offset = 45`, `SIGINT` на long poll, замер зависимостей, времени до ответа и [`dispatch_cost.rs`](../tests/dispatch_cost.rs).

<a id="registration"></a>

### Промежуточная веха: первая проверка персистентности после `R1`

**Статус:** Реализовано (однопользовательский, двухпользовательский групповой `by_chat_and_sender` и общий `by_chat` рестарт через реальные OS child-process на SQLite, миграции v0->v2, фенсинг владельца, различие ошибок и веб-рестарт `A4` проверены в [`sqlite_kv.rs`](../crates/sqlite/tests/sqlite_kv.rs) и [`examples/webrooms/src/tests.rs`](../examples/webrooms/src/tests.rs)) · **Зависимости:** `get`/`compare_and_set` из [`S1`](#s1) + ключ, версионирование и кодек из [`S2`](#s2)

Доказывает восстановление **между ходами** на одном файле SQLite и двух последовательных запусках процесса (тот же формат сессий нужен для миграции в кластере [`R6`](#r6)):
- [x] 1. В одной группе два участника запускают [регистрацию](../tests/scenes.rs): первый вводит `"Anya"` и видит `"Save name Anya?"`, второй выбирает имя; обе сессии сохранены на диск (`ac_m3_registration_two_member_group_isolation_by_chat_restart_and_error_taxonomy`).
- [x] 2. Остановить процесс, открыть тот же файл во втором OS-процессе, ответить `"yes"` от первого участника -> `"Done"`, сохранённое имя и неизменный шаг второго участника (`sqlite_kv.rs`).
- [x] 3. В отдельном прогоне с `by_chat` первый вводит имя, после OS-рестарта второй подтверждает -> оба читают один сохранённый результат (`sqlite_kv.rs`).
- [x] 4. Повторить чтение со старой и неизвестной версиями схемы (провал миграции не портит запись); под конкурентными записями различить устаревшую версию (`RevisionConflict`), потерю владения (`StaleOwnerEpoch`) и ошибку диска (`Storage`) ([`storage.rs`](../crates/storage/tests/storage.rs), [`sqlite_kv.rs`](../crates/sqlite/tests/sqlite_kv.rs)).
- [x] 5. Для [`A4`](#a4) повторить рестарт на веб-диалоге с новым сокетом и восстановлением шага без локальной истории браузера ([`ac_a4_1_real_os_process_restart_restores_pending_name_without_persisting_sockets`](../examples/webrooms/src/tests.rs)).

<a id="m2"></a>

### M2. Admin-модуль как подключаемый плагин
**Статус:** Реализовано · **Состав:** [`C3`](#c3), [`C5`](#c5), [`P2`-`P7`](#p2), [`D1`](#d1), [`T1` клики](#click) · **Тесты:** [`examples/admin_feature/admin.rs`](../examples/admin_feature/admin.rs), [`tests/dsl/`](../tests/dsl/main.rs), [`tests/m2_examples_acceptance.rs`](../tests/m2_examples_acceptance.rs), [`tests/p2_p3_routing_middleware.rs`](../tests/p2_p3_routing_middleware.rs), [`crates/tokio/tests/p3_p4_p7_runtime.rs`](../crates/tokio/tests/p3_p4_p7_runtime.rs)

Перевод подтверждения удаления в [`admin_feature`](../examples/admin_feature/admin.rs) с команды на кнопку с отдельным подсчётом операций очистки и пользовательских ответов.

- [x] **Этап 1 (Команды и права, `P2`-`P4`):** плагин встраивается в бота со своими сервисами и fallback; меню и `allowed_updates` выводятся из метаданных; `/limit 5` и ошибки ввода; чужие команды проходят мимо; отказ завершает ход; сервис прав вызывается только для совпавших ветвей.
- [x] **Этап 2 (Подтверждение кнопкой, `D1`, `P6`, `T1` клики):** переключение пользователя, отзыв прав и новый запрос дают 0 очисток; два клика по валидной кнопке дают 1 очистку; старая кнопка не закрывает новое подтверждение; `/cancel` работает после отзыва прав на медиа.
- [x] **Этап 3 (Файлы и время, `C3`, `P7`, часы `T2`):** смесь фото, файла и URL, перемежающиеся два альбома, обрыв скачивания -> альбомы не путаются, старый таймер не сбрасывает новый альбом, не остаются частичные файлы и зависший `typing`.
- [x] **Этап 4 (Ответы и ретраи, `P5`, `C5`):** разбиение форматированного текста с эмодзи, правка черновика, финал стрима без хвостового курсора и с точными UTF-16 спанами; отмена прерывает backoff; одноразовый поток не читается дважды.
- [x] **Критерий выхода `M2`:** работают [примеры 01-03](#parity-examples), клавиатуры и rate limit из `04`, альбом `05` и стриминг `07` ([`m2_examples_acceptance.rs`](../tests/m2_examples_acceptance.rs); поиск и Stars из `04` закрыты в [`E1`-`E2`](#e1)).

<a id="m3"></a>

### M3. Эксплуатация: сбои посреди хода и нагрузка
**Статус:** Реализовано · **Состав:** [`C6`](#c6), [`R3`](#r3), [`R4`](#r4), [`S1`-`S4`](#s1), [`S7`](#s7), [`MSG2`](#msg2), [`T2`](#t2), примеры `08` и `09`

Убийство процесса во время обработки `"yes"` в каждой точке [матрицы крашей `S7`](#s7) на стенде `T2` с раздельной сверкой состояния формы, строк БД, очереди, намерений и фактических запросов к серверу.

- [x] **Поллинг и пропуск батча (`R2` + `S7`):** на `[41, 43, 44]` тикет `44` удерживается за пропуском `43` поверх истёкшего TTL и рестарта, дедуплицирует `[43, 44]` и сдвигает курсор на `45` только после допуска `43` ([`ac_s7_4_polling_retains_ticket_44_past_gap_43_across_restart_until_offset_45`](../crates/sqlite/tests/durable_s7_msg2_msg3.rs) и кластерный поллинг в [`cluster_telegram.rs`](../crates/cluster-telegram/tests/cluster_telegram.rs)).
- [x] **Вебхук ([пример 09](#parity-examples), `R3` + `R4`):** встраивание рядом с `/status` в [`examples/webhook`](../examples/webhook/README.md), торможение записи на диск, потеря HTTP-ответа -> `503` при неподтверждённом приёме, `200` для уже принятого дубля, OS-краши и shutdown с проверкой состояния после рестарта ([`r4_webhook.rs`](../crates/axum/tests/r4_webhook.rs), [`r4_webhook_durable.rs`](../crates/sqlite/tests/r4_webhook_durable.rs)).
- [x] **Групповой бот ([пример 08](#parity-examples), `S1` + `S2` + `S4`):** личный (`2`), групповой (`5`) и глобальный (`9`) счётчики, `/remind` переживает реальный OS-рестарт с заменой по ID, два SQLite-воркера никогда не захватывают одну задачу одновременно, скоупы команд и миграция `v0 -> v1` ([`examples/group`](../examples/group/README.md), [`group_bot_m3_acceptance.rs`](../examples/group/tests/group_bot_m3_acceptance.rs)).
- [x] **Рассылка и нагрузка (`C6` + `R3` + `T2`):** сравнение интерактивной задержки (база, `Burst`, `Smooth`, резерв приоритета) через полного бота; остановка рассылки останавливает ленивый источник, будит ожидающих и освобождает память получателей при drop отчёта ([`ac_m3_bot_level_c6_t2_burst_vs_smooth_cancel_waiters_and_report_drop`](../crates/tokio/tests/queue_broadcast.rs)); профили 20 000 и 100 000 ключей замерены в [`post_r6_bench.rs`](../crates/cluster-net/tests/post_r6_bench.rs).
- [x] **Критерий выхода `M3`:** `S7` краш-матрица, `MSG2` потерянный ответ (`Unknown`), поллинг `[41, 43, 44]`, вебхук `09`, групповой бот `08`, двухпользовательский/`by_chat` рестарт [регистрации](#registration) и сквозной ботовой прогон `C6`+`T2` подтверждены.

<a id="m4"></a>

### M4. Бронирование ресторана переживает рестарт
**Статус:** Реализовано · **Состав:** [`D2`-`D5`](#d2), [`E3`](#e3), [`T3`](#t3), [`P5`-`P6`](#p5) · **Тесты:** [`examples/restaurant/tests/restaurant_m4_acceptance.rs`](../examples/restaurant/tests/restaurant_m4_acceptance.rs), [`t3_snapshots.rs`](../crates/testing/tests/t3_snapshots.rs), [`d2_flow.rs`](../crates/flow/tests/d2_flow.rs)-[`d5_widgets_and_subdialogs.rs`](../crates/flow/tests/d5_widgets_and_subdialogs.rs), [`e3_i18n.rs`](../crates/i18n/tests/e3_i18n.rs)

- [x] **Шаг 1 (Данные `D2` + `D3`):** регистрация, выбор даты, возврат `Back`, смена ответа; после рестарта сохраняются инстанс и история; другой участник группы видит свою форму.
- [x] **Шаг 2 (Одно окно `D4` + драйвер `T3`):** один путь прогоняется через `DialogDriver` и реальную `Program` с совпадением состояния, `message_id` и вызовов; после замены сообщения и после правок на месте (`@<rev>`) старые кнопки ничего не делают.
- [x] **Шаг 3 (Вложенная форма `D5` + `E3`):** смена языка (с обновлением `setMyCommands`, текстов, кнопок и виджетов), выбор слота на странице 2, реальный OS-краш `abort()` дочернего процесса внутри формы адреса (`parity_restaurant_step_4_os_abort_mid_address_subdialog`), возврат на родительское окно после рестарта и двойное подтверждение брони.
- [x] **Критерий выхода `M4`:** в [ресторане 06](#restaurant) пройдены все 8 шагов (включая OS-краш-матрицу шагов 6-7 и гонку `MSG5`), двойная доставка подтверждения создаёт ровно 1 бронь, подтверждены все 56 базовых ([`t3-snapshot-parity.md`](roadmap/t3-snapshot-parity.md)) и 8 ресторанных `insta`-снапшотов (включая полный `booking_dialog_graph`).

<a id="m5"></a>

### M5. Магазин, крейты-компаньоны и паритет с Telega
**Статус:** Реализовано · **Состав:** [`E1`-`E2`](#e1), [`E4`-`E5`](#e4), [`S5`](#s5), [`T3`](#t3), [`T4`](#t4)

- [x] **Магазин и Stars (`E1` + `E2`, примеры `04` и `10`):** поиск по deep link до последней страницы, донат Stars и покупка ([`examples/store`](../examples/store/README.md), [`store_e1_e2.rs`](../examples/store/tests/store_e1_e2.rs)); отказ pre-checkout не выдаёт товар; дубль квитанции не выдаёт вторую копию; durable-возвраты проверены отдельно.
- [x] **Mini Apps и спецсобытия (`E4` + `E5`):** верификация Mini App (`relega-webapp`) до выдачи доверенных данных; реакции, все 29 спецсобытий и HTML-виджеты Bot API 10.4 с проверкой подписок, целей ответа и неизвестных вариантов ([`e4_webapp.rs`](../crates/webapp/tests/e4_webapp.rs), [`e5_reactions_and_104.rs`](../tests/e5_reactions_and_104.rs)).
- [x] **Внешние хранилища (`S5`):** `S5.1`-`S5.3`, `S1`/`T2`/`S2`/`S4`/`MSG5`, восстановление персистентного `D2` (`relega-flow`) и краш-матрица `S7`/`S8` на PostgreSQL 17, Redis 7.4 и Valkey 8 проходят без пропусков в `cargo relega test backends` и джобе `backends` в [`.github/workflows/ci.yml`](../.github/workflows/ci.yml).
- [x] **Сверка паритета и релиз (`T3` + `T4` + [Parity](#track-parity)):** 56 базовых + 8 ресторанных снапшотов (`T3`), все 11 из 11 ботов (`00`-`10`), 5 внешних standalone-потребителей (`echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`), проверка README/лицензий всех крейтов и таблица расхождений с `f29d114` в [`parity.md`](roadmap/parity.md).
- [x] **Критерий выхода `M5`:** приложены отчёты верификации, матрица поддерживаемых версий в [`parity.md`](roadmap/parity.md) и [эксплуатационный гайд](operations.md) по апгрейдам, дренажу диалогов и восстановлению; готовность кластера и плат заявляется строго по их собственным сьютам.

---

<a id="track-parity"></a>

## 20. Матрица паритета с Telega (Gleam `f29d114`)

Источник: [docs/roadmap/parity.md](roadmap/parity.md)

**Базовая ревизия сравнения:** [`telega-gleam` коммит `f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/) (пакет v4.0.1 + Unreleased): 71 Gleam-модуль в `src`, 9 пакетов-компаньонов, 11 примеров, отдельный codegen, 56 core snapshots и 8 example snapshots. Архивная схема Bot API `10.4` (`codegen/snapshots/10.4.json`) имеет SHA-256 `d0d0c10ee0f1b3f4e6262a678f381106637a61c0b77525ffb27f16a675bf324a`. Идеи из старых родмапов Telega без рабочего кода не считаются долгом портирования.

### Намеренные отличия Relega от базы Telega 10.4

1. **Bot API 10.5 (`C7`, коммит спецификации `dec1bc21faace4d2b34469f0a1d72fe730c8bb8a`):** `getMe` возвращает `BotFullInfo` вместо `User` (включая `Polling::on_start(&BotFullInfo)`); 10 бот-полей перенесены с `User` на `BotFullInfo`; добавлен идемпотентный `setMySettings` (194 метода / 997 полей / 426 типов); добавлен `WriteAccessAllowed.inviter`; `RichBlockExpandableBlockQuotation` и `InputRichBlockExpandableBlockQuotation` заменили `text` на `blocks`.
2. **Точные дуальные ответы (`C4`):** все 7 методов `Message | Boolean` декодируют обе ветви через `MessageOrBoolean` (а не только `Message`).
3. **Расширения Rust-клиента (`C3`, `C5`, `C6`):** runtime-agnostic `ByteStream`, ограниченные скачивания `DownloadBody`/`FileDownload`, `Outcome::{Transient, Permanent, Unknown}`, раздельные `RetryOn::{Never, OnlyIdempotent, Always}` для `5xx` и обрывов, `Pacing::{Burst, Smooth}` и pre-serialization `Request::target_chat_id()` включая multipart.
4. **Обязательная ревизия `@<rev>` в колбэках диалогов (`D4`, [`t3-snapshot-parity.md`](roadmap/t3-snapshot-parity.md)):** каждый `dlg:` payload включает компактную base36-ревизию рендера (`dlg:<dialog>:<window>@<rev>:<action>[:<arg>]`, резерв 4 байт `@zzz` при сборке), чтобы отбрасывать устаревшие клики даже после правок на месте `editMessageText` с тем же `message_id`.

### Покрытие 66+ исходных модулей и тестовых сьют Telega

| Контракт Relega | Модули `src/telega/` | Тесты `test/*_test.gleam` |
| --- | --- | --- |
| [`B0`](#b0) [`C1`](#c1) [`C4`](#c4) | `api`, `model/types`, `model/decoder`, `model/encoder`, `internal/method_info` | `api_contract`, `decoder`, `method_info`, `bot_api_104` |
| [`C2`](#c2) [`C5`](#c5) | `client`, `error`, `internal/config`, `internal/utils` | `client`, `error`, `token_parsing`, `utils` |
| [`C3`](#c3) [`P7`](#p7) | `file`, `internal/multipart`, `media_group` | `multipart_upload`, `media_group`, `media_group_incoming` |
| [`C6`](#c6) | `internal/request_queue`, `broadcast` | `request_queue`, `broadcast` |
| [`P1`](#p1) | `update`, `internal/update_info` | `update_decoding`, `update_info`, `update_target` |
| [`P2`](#p2) [`P4`](#p4) | `router`, `internal/routing` | `router`, `router_v3`, `filters`, `command_sync` |
| [`P3`](#p3) [`T1`](#t1) | `context`, `roles`, `scope`, `internal/scope`, `internal/coerce`, `internal/rate_limiter` | `dependencies`, `roles`, `scope`, `pre_router`, `rate_limit`, `handler_timeout` |
| [`P5`](#p5) [`P6`](#p6) [`P7`](#p7) | `reply`, `format`, `keyboard`, `chat_action` | `reply`, `reply_shortcuts`, `format`, `keyboard`, `ephemeral`, `chat_action` |
| [`R1`](#r1) [`R2`](#r2) [`R3`](#r3) | `telega`, `bot`, `internal/registry`, `internal/ets_table` | `telega`, `builder_v3`, `bot`, `registry`, `chat_lifecycle`, `supervised`, `load` |
| [`R2`](#r2) | `polling` | `polling`, `polling_concurrency`, `polling_resilience` |
| [`R3`](#r3) [`T2`](#t2) | `telemetry`, `internal/log`, `internal/signal` | `telemetry`, `observability`, `lifecycle`, `signal` |
| [`R4`](#r4) | `webhook`, `webhook_reply` | `webhook`, `webhook_reply` |
| [`S1`](#s1) [`S2`](#s2) [`S5`](#s5) | `storage`, `storage/ets`, `store`, `testing/storage` | `storage`, `store`, `session_scope` |
| [`S3`](#s3) | `dead_letter`, `idempotency` | `reliability`, `idempotency` |
| [`S4`](#s4) | `jobs` | `jobs` |
| [`D1`](#d1) [`T1`](#t1) | `testing/context`, `testing/conversation`, `testing/factory`, `testing/handler`, `testing/mock` | `conversation` |
| [`D2`](#d2) [`D3`](#d3) | `flow/action`, `flow/builder`, `flow/compose`, `flow/engine`, `flow/handler`, `flow/instance`, `flow/registry`, `flow/storage`, `flow/types` | `flow` |
| [`D4`](#d4) [`D5`](#d5) | `dialog`, `dialog/engine`, `dialog/render`, `dialog/types`, `dialog/widget` | `telega/dialog`, `telega/dialog_sub`, `telega/dialog_widget` |
| [`T3`](#t3) | `testing/dialog`, `testing/graph`, `testing/render` | `telega/graph`, `telega/render` |
| [`E1`](#e1) | `deep_link`, `inline_mode` | `deep_link`, `inline_mode` |
| [`E2`](#e2) | `payments` | `payments`, `paid_media` |
| [`E5`](#e5) | `reactions` | `reactions` |

Отдельно отслеживаются: `codegen`, `dialog_driver`, 56 core snapshots, 8 example snapshots; Erlang FFI (`telega_ets_ffi.erl`, `telega_process_ffi.erl`) отображаются в [`R1`](#r1), [`R3`](#r3), [`S1`](#s1) через эквивалентное поведение (без прямого переноса PID, forced casts и BEAM GC).

### Девять пакетов-компаньонов Telega

| Пакет Gleam | Цель в Relega | Условие паритета |
| --- | --- | --- |
| `telega_httpc` | [`C2`](#c2) [`C3`](#c3) [`C6`](#c6) | Таймауты, JSON, бинарные запросы, интеграция с очередью. |
| `telega_hackney` | [`C2`](#c2) [`C3`](#c3) | Сверка `reqwest` и `ureq` по таймаутам соединения/запроса, конвертам ошибок и потерянным ответам. |
| `telega_mist` | [`R4`](#r4) | Обработчик запросов, лимит тела, health probe, ответ Telegram в HTTP-ответе. |
| `telega_wisp` | [`R4`](#r4) | Встраивание в существующий роутер с пробросом чужих путей. |
| `telega_storage_sqlite` | [`S1`](#s1) | Файловая БД, миграция, имя таблицы, TTL, атомарность, рестарт. |
| `telega_storage_postgres` | [`S5`](#s5) | Два конкурентных соединения и идемпотентная ремиграция. |
| `telega_storage_redis` | [`S5`](#s5) | Нативный TTL, атомарные записи и пагинированный scan с таймаутом. |
| `telega_i18n` | [`E3`](#e3) | Каталоги, плюрализация, разрешение локалей, команды и системные кнопки. |
| `telega_webapp` | [`E4`](#e4) | Парсинг, верификация, истечение срока и `answerWebAppQuery`. |

<a id="parity-updates"></a>

### Все 29 вариантов `Update`

| Поля Bot API | Специфическая проверка |
| --- | --- |
| `message`, `edited_message`, `channel_post`, `edited_channel_post` | Автор vs чат, текст, команда, подпись, фото/видео/аудио/голос, WebApp, обычное сообщение; редактирование не перезапускает команду отправки. |
| `business_connection`, `business_message`, `edited_business_message`, `deleted_business_messages`, `guest_message` | Раздельные цели ответа, `business_connection_id`, пакетное удаление по списку ID. |
| `message_reaction`, `message_reaction_count` | Реакция конкретного пользователя/чата отдельно от агрегированных счётчиков. |
| `inline_query`, `chosen_inline_result`, `callback_query` | События без чата, доступные и недоступные сообщения, автор клика. |
| `widget_query`, `shared_widget_query` | Раздельные маршруты, тип payload и идентификатор общего виджета. |
| `shipping_query`, `pre_checkout_query`, `purchased_paid_media` | Обслуживание во время активного ожидания; `successful_payment` приходит внутри `message`. |
| `poll`, `poll_answer` | Анонимный объект опроса и голос конкретного пользователя или чата. |
| `my_chat_member`, `chat_member`, `chat_join_request` | Статус самого бота, статус участника и отдельная заявка на вступление. |
| `chat_boost`, `removed_chat_boost` | Различие добавления и снятия буста. |
| `managed_bot`, `subscription`, `stopped_message_generation` | Сырой объект доступен хендлерам и включается в подписку. |

<a id="parity-examples"></a>

### Одиннадцать сквозных ботов-примеров

| Пример | Майлстоун | Статус | Что воспроизвести в Rust |
| --- | --- | --- | --- |
| `00-echo-bot` | [`M1b`](#m1b) | [x] Готово | `/start`, `/help` и два текста одной `app(api)` в автономном приложении (мок + поллинг). |
| `01-commands-bot` | [`M2`](#m2) | [x] Готово | `/dice` вызывает `sendDice` 1 раз; команды попадают в меню и не дублируются catch-all текстом ([`m2_examples_acceptance.rs`](../tests/m2_examples_acceptance.rs)). |
| `02-session-bot` | [`M2`](#m2) | [x] Готово | До `/set_name` произвольный текст не меняет имя; после ввода `/get_name` отдаёт имя только этому пользователю ([`m2_examples_acceptance.rs`](../tests/m2_examples_acceptance.rs)). |
| `03-conversation-bot` | [`M2`](#m2) | [x] Готово | Сбор имени в изолированном хендлере, цепочке команд и полном боте; `/help` и `/cancel` работают посреди формы ([`m2_examples_acceptance.rs`](../tests/m2_examples_acceptance.rs)). |
| `04-keyboard-bot` | [`M2`](#m2) -> [`M5`](#m5) | [x] Готово | В `M2`: reply/inline клавиатуры, форматирование, лимит 5 событий за 3 с ([`m2_examples_acceptance.rs`](../tests/m2_examples_acceptance.rs)). В `M5`: поиск и Stars ([`examples/store`](../examples/store/tests/store_e1_e2.rs)). |
| `05-media-group-bot` | [`M2`](#m2) | [x] Готово | 1 URL шлёт фото, несколько URL шлют альбом; отсутствующий URL, сбой скачивания и нечитаемый файл дают разные исходы ([`m2_examples_acceptance.rs`](../tests/m2_examples_acceptance.rs)). |
| `06-restaurant-booking` | [`M4`](#m4) | [x] Готово | Полный [8-шаговый сценарий ниже](#restaurant), реальные OS-краши и все 8 ресторанных + 56 базовых UI-снапшотов ([`restaurant_m4_acceptance.rs`](../examples/restaurant/tests/restaurant_m4_acceptance.rs)). |
| `07-streaming-bot` | [`M2`](#m2) | [x] Готово | Воспроизводимый поток чанков, промежуточный текст, правки, переполнение и финал без хвостового курсора ([`m2_examples_acceptance.rs`](../tests/m2_examples_acceptance.rs)). |
| `08-group-bot` | [`M3`](#m3) | [x] Готово | Личный (`2`), групповой (`5`) и глобальный (`9`) счётчики, `/remind` переживает реальный OS-рестарт, два SQLite-воркера не захватывают одну задачу одновременно ([`examples/group`](../examples/group/README.md)). |
| `09-webhook-wisp` | [`M3`](#m3) | [x] Готово | Монтирование рядом с другими HTTP-маршрутами, секрет, health probe, backpressure, дубликат, OS-краши и graceful shutdown ([`examples/webhook`](../examples/webhook/README.md), [`r4_webhook.rs`](../crates/axum/tests/r4_webhook.rs), [`r4_webhook_durable.rs`](../crates/sqlite/tests/r4_webhook_durable.rs)). |
| `10-inline-and-payments` | [`M5`](#m5) | [x] Готово | Пагинированный поиск до последней страницы, счёт, отказ и приём pre-checkout, дубль квитанции, одна выдача и возврат ([`examples/store`](../examples/store/tests/store_e1_e2.rs)). |

<a id="restaurant"></a>

### Полный сценарий приёмки ресторана `06` после рестарта (`M4`)

Подтверждено в [`examples/restaurant/tests/restaurant_m4_acceptance.rs`](../examples/restaurant/tests/restaurant_m4_acceptance.rs) на временной SQLite-БД с `ManualClock`, офлайн-клиентом и реальными OS child-process `abort()` крашами:
- [x] **1. Регистрация и изоляция:** новый пользователь открывает список броней до регистрации (видит промпт), вводит невалидные имя, телефон и email, исправляет -> ровно 1 профиль; второй пользователь в том же чате не видит чужие данные (`parity_restaurant_steps_1_to_5_and_8_sqlite_restart_suite`).
- [x] **2. Язык и меню из БД:** смена языка, переход категория -> блюдо, удаление блюда в тестовой БД и `refresh` -> пояснение на выбранном языке, возврат в категорию работает (`parity_restaurant_steps_1_to_5_and_8_sqlite_restart_suite`).
- [x] **3. Форма `/book`:** исправление даты, выбор времени на 2-й странице, числа гостей, зоны и нескольких предпочтений; переход на фото и обратно; сохранение старого `message_id` и payload кнопки (`parity_restaurant_steps_1_to_5_and_8_sqlite_restart_suite`).
- [x] **4. Краш внутри вложенной формы адреса:** на подтверждении открыть субформу адреса, ввести город и убить реальный OS-процесс `abort()` до ввода улицы; после рестарта на том же файле следующий ввод завершает дочернюю форму; на родительском экране видны город, улица, слот, гости, предпочтения и язык (`parity_restaurant_step_4_os_abort_mid_address_subdialog`).
- [x] **5. Защита от устаревших кликов и дублей:** клик по старому сообщению и клик от другого пользователя дают `0` броней, текущее окно остаётся рабочим для владельца; двойная доставка валидного подтверждения даёт ровно `1` бронь в БД и 1 подтверждение клиенту (`parity_restaurant_steps_1_to_5_and_8_sqlite_restart_suite`).
- [x] **6. Краш ДО коммита брони:** после реального OS-краша и рестарта `0` броней, экран подтверждения всё ещё открыт, сообщение об успехе не отправлено; повторное подтверждение создаёт `1` бронь (`parity_restaurant_steps_6_and_7_os_crash_matrix_and_msg5_race`).
- [x] **7. Краши ПОСЛЕ коммита и потеря ответа отправки:** два отдельных прогона с реальными OS-крашами (после коммита брони до удаления формы; после удаления формы до отправки уведомления) -> после рестарта ровно `1` бронь, статус виден по операционному ключу [`S3`](#s3); при потере ответа отправки ([`S7`](#s7)) бронь остаётся зафиксированной, уведомление получает статус `Unknown` (`parity_restaurant_steps_6_and_7_os_crash_matrix_and_msg5_race`).
- [x] **8. Отмена `/cancel`:** бронь не создаётся, кнопки закрытой формы не срабатывают (`parity_restaurant_steps_1_to_5_and_8_sqlite_restart_suite`).

### Процедура обновления базовой линии паритета

```sh
git -C ../telega-gleam rev-parse HEAD
git -C ../telega-gleam ls-files 'src/*.gleam' 'telega_*/src/*.gleam'
git -C ../telega-gleam ls-files 'test/*_test.gleam' 'examples/*/README.md' '*.accepted'
cmp codegen/snapshots/10.4.json ../telega-gleam/codegen/api.json
cargo relega api-diff
cargo relega codegen --check
```

---

<a id="gates"></a>

## 21. Верификационные ворота и открытые вопросы

Источник: [docs/roadmap.md](roadmap.md#open-questions-and-verification-gates)

Контрольные стоп-сигналы, при срабатывании которых работа останавливается на пересмотр дизайна:

| Когда проверять | Что проверить | Сигнал к пересмотру дизайна |
| --- | --- | --- |
| Перед добавлением нового канала | Прогнать [`A1`](#a1) и [`A2`](#a2) с прикладным событием и независимым графом зависимостей. | Сцене требуется поддельный Telegram `Update`, сокет в состоянии или HTTP-адаптер для компиляции. |
| На каждом обновлении контракта | Обязательные параметры, взаимоисключающие адреса, объединения результатов и файловые источники. | Валидный callback-only запрос не строится, или невалидный ответ считается успехом. |
| Перед публикацией DSL | Вывод типов между модулями, порядок маршрутов, лайфтаймы `Res`, `State` и `Grant`. | Два плагина требуют `dyn`, ручной записи всей цепочки типов или ломаются только в `run`; проверить стоимость статического диспатча через [`T1`](#t1). |
| Перед долговечным приёмом | Краш по обе стороны [приёма (`Admission`)](decisions/proposed/architecture/durable-turns.md#admission) и завершения. | Подтверждённый вход пропадает, изменённый payload выигрывает гонку дублей или устаревший владелец коммитит. |
| Перед надёжными внешними эффектами | Потеря ответа получателя и прерывание локального подтверждения. | Неидемпотентная отправка молча повторяется, или новый владелец теряет неразрешённую запись. |
| Перед компакцией истории | Медленный подписчик, офлайн-продюсер и повреждённый чекпоинт. | Повтор снова мутирует состояние внутри обещанного окна, или пропуск курсора проходит незамеченным. |
| Перед выкаткой на плату | Отключение питания на каждой записи во flash и переполнение очереди ожидания. | Счётчик откатывается, ID переиспользуется или устройство подтверждает потерянный запрос. |
| Перед первым персистентным диалогом | Стабильные ключи, версии схем, истечение и защита от старых кнопок. | Апгрейд приложения сбрасывает форму, или старая кнопка мутирует новую бронь (блокирует релиз без теста миграции). |
| Перед [сетевым запуском (`R5`)](#r5) | Версии ключей и протокола, воркер вне тройки реплик, отказ при потере кворума. | При разделении сети два узла принимают решения по одному агенту, или потеря первого узла останавливает сеть. |
| После [ручного handoff (`R6`)](#cluster-load) | Пороги переноса нагруженного актора, компакция лога и смена членства реплик. | Частый пинг-понг миграций, потеря тикета или два владельца одной сессии. |
| Перед заявлением паритета | Отличия от Telega, MSRV, совместимость крейтов, матрица 11 примеров. | Любой необъяснённый пробел возвращает задачу в активную работу. |
